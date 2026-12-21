"""A security spread as a curve of its own: dated pillars that are free
parameters and risk on their own axis, or a declared constant that is not.
The security-spread pin takes a `SpreadCurve`.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import risk_pair

D = datetime.date
VALUATION = D(2026, 1, 1)
P1, P2, P3 = D(2027, 1, 1), D(2029, 1, 1), D(2031, 1, 1)


def dated(s1=0.004, s2=0.006, s3=0.005) -> hlx.curves.SpreadCurve:
    return hlx.curves.SpreadCurve(VALUATION, [(P1, s1), (P2, s2), (P3, s3)])


def test_a_dated_spread_reads_linearly_and_flat_beyond():
    c = dated()
    assert c.reference_date() == VALUATION
    assert c.pillars() == [(P1, 0.004), (P2, 0.006), (P3, 0.005)]
    # At a pillar, the pillar.
    assert c.spread(P2) == 0.006
    # Between, the linear blend in year fraction.
    mid = D(2028, 1, 1)
    w = (mid - P1).days / (P2 - P1).days
    assert c.spread(mid) == pytest.approx(0.004 + (0.006 - 0.004) * w, abs=1e-15)
    # Beyond the last and before the first, flat.
    assert c.spread(D(2040, 1, 1)) == 0.005
    assert c.spread(D(2026, 6, 1)) == 0.004
    # The factor the spread alone contributes.
    tau = (mid - VALUATION).days / 365.0
    assert c.discount(mid) == pytest.approx(math.exp(-c.spread(mid) * tau), abs=1e-15)
    with pytest.raises(ValueError):
        hlx.curves.SpreadCurve(VALUATION, [(P2, 0.01), (P1, 0.01)])
    with pytest.raises(ValueError):
        hlx.curves.SpreadCurve(VALUATION, [(VALUATION, 0.01)])


def test_a_flat_spread_is_a_declared_constant():
    f = hlx.curves.SpreadCurve.flat(VALUATION, 0.005)
    assert f.pillars() == []
    assert f.spread(P1) == 0.005 and f.spread(D(2040, 1, 1)) == 0.005
    tau = (P3 - VALUATION).days / 365.0
    assert f.discount(P3) == pytest.approx(math.exp(-0.005 * tau), abs=1e-15)
    with pytest.raises(ValueError):
        hlx.curves.SpreadCurve.flat(VALUATION, math.nan)


def _market() -> hlx.MarketContext:
    discount = hlx.curves.DiscountCurve(
        VALUATION,
        [(D(2031, 1, 1), math.exp(-0.03 * 5)), (D(2037, 1, 1), math.exp(-0.032 * 11))],
    )
    return hlx.MarketContext(VALUATION).with_discount("USD", discount)


def _bond() -> hlx.Instrument:
    bond = hlx.products.fixed_rate_bond("USD", VALUATION, P3, coupon=0.05, frequency="Annual", day_count="30/360", face=1_000_000.0)
    return hlx.products.callable_bond(bond, [], security_spread="CORP1")


def test_the_pinned_spread_prices_and_risks_by_its_shape():
    bond = _bond()
    assert ("security_spread", "CORP1") in bond.market_data_needs()
    flat = _market().with_security_spread("CORP1", hlx.curves.SpreadCurve.flat(VALUATION, 0.005))
    level = _market().with_security_spread("CORP1", dated(0.005, 0.005, 0.005))
    sloped = _market().with_security_spread("CORP1", dated())
    # A dated spread at one level is the flat spread.
    assert bond.npv(level) == pytest.approx(bond.npv(flat), abs=1e-6)
    # A sloped one prices differently, and lower where the spread is wider.
    assert bond.npv(sloped) < bond.npv(flat)
    # Risk: one row per pillar for the dated spread, none for the declared one.
    book = hlx.Book().add("B", bond, 1.0)
    _, dated_rows = risk_pair(book, sloped)
    spread_rows = [k for k, _ in dated_rows.to_rows() if "CORP1" in k]
    assert len(spread_rows) == 3, spread_rows
    _, flat_rows = risk_pair(book, flat)
    assert [k for k, _ in flat_rows.to_rows() if "CORP1" in k] == []
    with pytest.raises(hlx.PricingError):
        bond.npv(_market())
