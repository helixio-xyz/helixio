"""A coupon payoff's vega lands on the smile columns it reads, from Python.

A collared IBOR leg reads the cap smile at its cap
and floor, so its vega sits on the strike columns bracketing them, and the
rows sum to a parallel bump of the surface. The node-by-node check is in
`crates/helixrs/tests/payoff_smile_risk.rs`.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, risk_pair

D = datetime.date
VALUATION = D(2026, 1, 2)
EXPIRIES = [0.25, 1.0, 2.0, 5.0]
STRIKES = [0.01, 0.02, 0.03, 0.04, 0.05]


def market(shift: float = 0.0) -> hlx.MarketContext:
    vols = [[0.0080 + 0.0004 * i - 0.05 * (k - 0.03) + shift for k in STRIKES] for i in range(len(EXPIRIES))]
    pillars = [D(2027, 1, 4), D(2045, 1, 6)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.029, pillars))
        .with_cap_vols("EUR", hlx.vols.RateVolSurface.smile(EXPIRIES, 0.5, STRIKES, vols))
    )


def collared_swap() -> hlx.Instrument:
    schedule = hlx.dates.Schedule.from_dates([D(2026, 7, 6), D(2027, 1, 6), D(2027, 7, 6), D(2028, 1, 6)])
    ends = [end for _, end in schedule.periods()]
    fixed = hlx.Leg(
        hlx.legs.fixed_rate_coupons(schedule, ends, "EUR", notional=1e6, fixed_rate=0.03, day_count="30/360"),
        "pay",
        "EUR",
    )
    floating = hlx.Leg(
        hlx.legs.ibor_coupons(schedule, ends, "EUR", notional=1e6, index="EUR-EURIBOR-6M", day_count="ACT/360"),
        "receive",
        "EUR",
    ).with_collar(cap=0.035, floor=0.022)
    return hlx.products.swap_from_legs(fixed, floating)


def test_a_collar_attributes_its_vega_to_the_columns_it_reads():
    swap = collared_swap()
    _, rows = risk_pair(hlx.Book().add("S", swap, 1.0), market())
    vega = {k: v for k, v in rows.to_rows() if "cap vol" in k}
    touched = {k for k, v in vega.items() if abs(v) > 1e-9}
    assert touched, "a collar has vega"
    assert not any("@ 1%" in k or "@ 5%" in k for k in touched), touched
    # Small against an 80bp normal vol: the value is strongly curved in it.
    bump = 1e-7
    parallel = (swap.npv(market(bump)) - swap.npv(market(-bump))) / (2 * bump)
    assert sum(vega.values()) == pytest.approx(parallel, rel=1e-6)
