"""The callable's effective risk, through the package.

The callable is the one product here whose cashflows depend on rates, so it is
the one whose duration is not its yield duration.
"""

import datetime
import math

import pytest

import helixio as hlx

REFERENCE = datetime.date(2026, 1, 1)
CALL = datetime.date(2028, 6, 15)


def _curve(z: float) -> hlx.curves.DiscountCurve:
    """A flat continuous curve whose pillars span the bond.

    Spanning matters: past the last pillar the curve extrapolates, and a
    parallel shift there is not the same operation.
    """
    pillars = []
    for date in (datetime.date(2028, 1, 1), datetime.date(2040, 1, 1)):
        t = (date - REFERENCE).days / 365.0
        pillars.append((date, math.exp(-z * t)))
    return hlx.curves.DiscountCurve(REFERENCE, pillars)


def _market(sigma: float) -> hlx.MarketContext:
    return hlx.MarketContext(REFERENCE).with_discount("USD", _curve(0.045)).with_hull_white("USD", 0.03, sigma)


def _callable(coupon: float, strike: float) -> hlx.Instrument:
    host = hlx.products.fixed_rate_bond(
        "USD", REFERENCE, datetime.date(2031, 1, 1), coupon=coupon, frequency="1Y", day_count="30/360", face=100.0
    )
    return hlx.products.callable_bond(host, [{"date": CALL, "price": strike, "kind": "call"}])


def test_a_callable_reports_its_effective_risk():
    risk = hlx.bonds.effective_risk(_callable(0.06, 100.0), _market(0.012))
    duration, convexity, dv01 = risk.effective_duration(), risk.effective_convexity(), risk.effective_dv01()
    assert all(math.isfinite(v) for v in (duration, convexity, dv01))
    assert duration > 0.0
    assert dv01 > 0.0
    # DV01 is the duration scaled by the price, per basis point.
    assert dv01 == pytest.approx(duration * 102.69 / 10_000.0, rel=1e-2)


def test_the_call_takes_away_duration_and_convexity():
    """Both fall as the call moves into the money — the option takes away
    exposure and takes curvature with it."""
    market = _market(0.012)
    far = hlx.bonds.effective_risk(_callable(0.06, 130.0), market)
    near = hlx.bonds.effective_risk(_callable(0.06, 100.0), market)
    assert near.effective_duration() < far.effective_duration()
    assert near.effective_convexity() < far.effective_convexity()


def test_a_missing_model_parameter_raises():
    """No NaN reaches a caller who asked for a risk number."""
    bare = hlx.MarketContext(REFERENCE).with_discount("USD", _curve(0.045))
    with pytest.raises(hlx.PricingError):
        hlx.bonds.effective_risk(_callable(0.06, 100.0), bare)


def test_a_non_callable_is_refused_by_name():
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    with pytest.raises(ValueError) as excinfo:
        hlx.bonds.effective_risk(swap, _market(0.012))
    assert "effective_risk" in str(excinfo.value)


def test_a_call_price_is_stated_clean_dirty_or_make_whole():
    host = hlx.products.fixed_rate_bond(
        "USD", REFERENCE, datetime.date(2031, 1, 1), coupon=0.06, frequency="1Y", day_count="30/360", face=100.0
    )
    m = _market(0.012)
    dirty = 101.5
    accrued = host.accrued(CALL)
    assert accrued > 0.0
    as_dirty = hlx.products.callable_bond(host, [{"date": CALL, "price": dirty, "kind": "call", "basis": "dirty"}]).npv(m)
    as_clean = hlx.products.callable_bond(host, [{"date": CALL, "price": dirty - accrued, "kind": "call"}]).npv(m)
    assert as_dirty == pytest.approx(as_clean, abs=1e-9)
    assert as_dirty != hlx.products.callable_bond(host, [{"date": CALL, "price": dirty, "kind": "call"}]).npv(m)
    # A make-whole call is booked but not exercised: the bullet's value.
    make_whole = hlx.products.callable_bond(host, [], make_whole=[(CALL, 25.0)])
    assert make_whole.npv(m) == hlx.products.callable_bond(host, []).npv(m)
    with pytest.raises(ValueError):
        hlx.products.callable_bond(host, [{"date": CALL, "price": dirty, "kind": "call", "basis": "mid"}])
