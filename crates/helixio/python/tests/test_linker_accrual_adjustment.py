"""`inflation_linked_bond(..., accrual_calendar=)`: the linker's real twin
accrues over rolled boundaries, as `FixedRateBond.with_accrual_adjustment`."""

import datetime
import math

import helixio as hlx

D = datetime.date
TODAY = D(2021, 9, 19)


def _linker(**kwargs) -> hlx.Instrument:
    return hlx.products.inflation_linked_bond(
        "EUR", "EUR-HICPXT", base_index=102.0, real_coupon=0.02, lag_months=3,
        frequency="SemiAnnual", day_count="30/360", face=100.0,
        issue=D(2020, 5, 8), maturity=D(2026, 5, 8), **kwargs)


def _market() -> hlx.MarketContext:
    horizon = D(2041, 1, 1)
    discount = hlx.curves.DiscountCurve(
        TODAY, [(horizon, math.exp(-0.01 * (horizon - TODAY).days / 365.0))])
    def month(k: int) -> datetime.date:
        return D(2019 + k // 12, k % 12 + 1, 1)

    prints = [(month(k), 102.0 * 1.0017 ** k) for k in range(32)]
    levels = [(month(k), 102.0 * 1.0017 ** k) for k in range(31, 110)]
    return (hlx.MarketContext(TODAY).with_discount("EUR", discount)
            .with_inflation_curve("EUR-HICPXT", hlx.curves.InflationCurve(TODAY, levels))
            .with_fixings([("EUR-HICPXT", at, level) for at, level in prints]))


def test_a_linker_accrues_on_rolled_boundaries():
    """2021-11-08 is a Monday and 2021-05-08 a Saturday: the coupon paid in
    November 2021 accrues from the rolled 2021-05-10."""
    market = _market()
    rolled = _linker(accrual_calendar=hlx.Calendar("TARGET"), business_day_convention="following")
    table = rolled.cashflow_records(market).to_dict()
    assert table["accrual_start"][0] == D(2021, 5, 10)
    plain = _linker().cashflow_records(market).to_dict()
    assert plain["accrual_start"][0] == D(2021, 5, 8)
    assert rolled.npv(market) != _linker().npv(market)
