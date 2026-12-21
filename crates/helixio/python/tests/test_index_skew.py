"""An index's constituents adjusted to reprice it, from Python.

`credit.index_skew` solves one term structure of
hazard multipliers so the scaled constituents' intrinsic value is the index's
value at each maturity, as Rust's `index_skew` does.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import TRADE, flat_curve

D = datetime.date
NAMES = [("A", 0.25), ("B", 0.25), ("C", 0.25), ("D", 0.25)]


def sloped(short, long):
    t1 = (D(2029, 6, 20) - TRADE).days / 365.0
    t2 = (D(2033, 6, 20) - TRADE).days / 365.0
    return hlx.curves.SurvivalCurve(
        TRADE,
        [(D(2029, 6, 20), math.exp(-short * t1)), (D(2033, 6, 20), math.exp(-short * t1 - long * (t2 - t1)))],
    )


def market(curves):
    discount = flat_curve(TRADE, 0.03, [D(2032, 6, 20), D(2037, 6, 20)])
    m = (
        hlx.MarketContext(TRADE)
        .with_discount("USD", discount)
        .with_credit_curve("CDX.NA.IG.46v1", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40)
    )
    for (name, _), curve in zip(NAMES, curves):
        m = m.with_credit_curve(f"{name}/SeniorUnSec/XR14/USD", curve, 0.40)
    return m


def indices():
    return [
        hlx.products.index_credit_default_swap(
            "CDX.NA.IG", TRADE, 46, f"{years}Y", notional=10_000_000.0, side="buyer"
        )
        for years in (3, 5, 7)
    ]


def test_a_pool_on_the_index_curve_needs_no_adjustment():
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012)
    skew = hlx.credit.index_skew(indices(), NAMES, market([flat] * 4))
    assert [f for _, f in skew.segments()] == pytest.approx([1.0, 1.0, 1.0], abs=1e-10)


def test_a_pool_off_the_index_reprices_after_adjustment():
    m = market([sloped(0.006, 0.010), sloped(0.008, 0.012), sloped(0.010, 0.016), sloped(0.004, 0.009)])
    skew = hlx.credit.index_skew(indices(), NAMES, m)
    adjusted = skew.adjusted_market(m, NAMES)
    for index in indices():
        before = hlx.credit.index_intrinsic(index, NAMES, m).npv
        after = hlx.credit.index_intrinsic(index, NAMES, adjusted).npv
        assert abs(before - index.npv(m)) > 1.0
        assert abs(after - index.npv(m)) < 1e-3
    assert [p for p, _ in skew.segments()] == sorted(p for p, _ in skew.segments())
    # A curve adjusted alone is the curve the adjusted market holds.
    one = skew.adjust(sloped(0.006, 0.010))
    assert one.survival(D(2031, 1, 1)) == adjusted.credit_curve("A/SeniorUnSec/XR14/USD")[0].survival(D(2031, 1, 1))


def test_contracts_out_of_order_are_refused():
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012)
    with pytest.raises(hlx.PricingError):
        hlx.credit.index_skew(indices()[::-1], NAMES, market([flat] * 4))
