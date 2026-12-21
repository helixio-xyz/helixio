"""A CPI coupon in a leg: a real rate on a notional carried up by a price
index, read through the one observation every indexed product makes."""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def _market():
    v = D(2026, 1, 2)
    curve = hlx.curves.DiscountCurve.flat(v, 0.03)
    levels = hlx.curves.InflationCurve(v, [(D(2025, 11, 1), 324.0), (D(2031, 11, 1), 366.0)])
    return (
        hlx.MarketContext(v)
        .with_discount("USD", curve)
        .with_inflation_curve("US-CPI-U", levels)
    )


def _coupon(**kw):
    args = dict(notional=1e6, fixed_rate=0.01, day_count="ACT/365.FIXED", index="US-CPI-U", base_index=320.0)
    args.update(kw)
    return hlx.legs.cpi_coupon("USD", D(2026, 1, 15), D(2027, 1, 15), D(2027, 1, 15), **args)


def test_a_cpi_leg_declares_its_index_and_pays_the_indexed_real_rate():
    m = _market()
    leg = hlx.Leg([_coupon()], "receive", "USD")
    assert ("inflation", "US-CPI-U") in leg.market_data_needs()
    table = leg.cashflow_records(m)
    assert table["kind"] == ["Cpi"]
    rate = table["rate"][0]
    assert rate > 0.01, "the real rate is scaled up by the index ratio"
    assert table["amount"][0] == pytest.approx(1e6 * rate * 365 / 365, rel=1e-15)
    # Doubling the base halves the ratio, and so the coupon.
    half = hlx.Leg([_coupon(base_index=640.0)], "receive", "USD").cashflow_records(m)["rate"][0]
    assert half == pytest.approx(rate / 2, rel=1e-14)


def test_the_lag_defaults_to_the_indexs_own():
    m = _market()
    own = hlx.Leg([_coupon()], "receive", "USD").npv(m)
    assert hlx.Leg([_coupon(lag_months=3)], "receive", "USD").npv(m) == own
    assert hlx.Leg([_coupon(lag_months=2)], "receive", "USD").npv(m) != own


def test_a_strip_is_one_coupon_per_period():
    sched = hlx.dates.schedule(D(2026, 1, 15), D(2029, 1, 15), "1Y", hlx.Calendar("USNY"))
    pays = [end for _, end in sched.periods()]
    strip = hlx.legs.cpi_coupons(
        sched, pays, "USD", notional=1e6, fixed_rate=0.01, day_count="ACT/365.FIXED",
        index="US-CPI-U", base_index=320.0,
    )
    assert [c.kind() for c in strip] == ["Cpi"] * 3


def test_input_mistakes_are_value_errors():
    with pytest.raises(ValueError, match="not a registered price index"):
        _coupon(index="USD-SOFR")
    with pytest.raises(ValueError, match="base index"):
        _coupon(base_index=0.0)


def test_a_market_without_the_index_is_refused_by_name():
    v = D(2026, 1, 2)
    m = hlx.MarketContext(v).with_discount("USD", hlx.curves.DiscountCurve.flat(v, 0.03))
    with pytest.raises(Exception, match="inflation"):
        hlx.Leg([_coupon()], "receive", "USD").npv(m)


def test_a_cpi_coupon_cannot_sit_on_a_fixed_versus_floating_swap():
    sofr = hlx.products.vanilla_swap("USD", D(2026, 1, 5), D(2031, 1, 5), fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    fixed, floating = sofr.legs()
    with pytest.raises(ValueError, match="CPI coupon"):
        hlx.products.swap_from_legs(hlx.Leg([_coupon()], fixed.direction(), "USD"), floating)
