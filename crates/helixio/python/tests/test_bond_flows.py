"""A bond's remaining flows on its own time axis, and a callable's
maturity scenario, read from Python."""

import datetime

import pytest

import helixio as hlx
from helixio.products import fixed_rate_bond

D = datetime.date


def _bond():
    return fixed_rate_bond(
        "USD", D(2025, 5, 15), D(2030, 5, 15), coupon=0.045, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    )


def test_the_flows_are_what_the_yield_discounts():
    bond = _bond()
    settle = D(2026, 7, 1)
    flows = bond.flows(settle)
    assert flows.columns == ["accrual_end", "payment_date", "time", "amount"]
    assert flows["payment_date"][0] > settle and flows["payment_date"][-1] == D(2030, 5, 15)
    assert flows["amount"][-1] == pytest.approx(100 + 2.25)
    # ICMA time: a stub to the next coupon, then half a year a period.
    times = flows["time"]
    assert all(b - a == pytest.approx(0.5) for a, b in zip(times, times[1:]))
    # Discounted at the bond's own yield, they are its dirty price.
    y = 0.05
    dirty = sum(a / (1 + y / 2) ** (2 * t) for t, a in zip(times, flows["amount"]))
    assert dirty == pytest.approx(bond.price(y, settle, "dirty"), rel=1e-12)
    assert len(bond.flows(settle, day_count="ACT/365.FIXED")["time"]) == len(times)


def test_the_maturity_scenario_is_the_bullet_yield():
    callable_ = hlx.products.callable_bond(_bond(), [{"date": D(2028, 5, 15), "price": 100.0, "kind": "call"}])
    settle = D(2026, 7, 1)
    dirty = 101.5
    scenario = hlx.bonds.yield_to_maturity_scenario(callable_, dirty, settle)
    assert scenario == pytest.approx(_bond().yield_(dirty, settle, "dirty"), abs=1e-12)
    worst_date, worst = hlx.bonds.yield_to_worst(callable_, dirty, settle)
    assert worst <= scenario
