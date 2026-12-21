"""A range accrual in a leg: a fixed rate on the days an index fixes in range,
each day still to fix a pair of call-spread digitals off the cap vol surface."""

import datetime

import pytest

import helixio as hlx

D = datetime.date
V = D(2026, 1, 2)
IDX = "EUR-EURIBOR-3M"


def _market(vol=0.008):
    return (
        hlx.MarketContext(V)
        .with_discount("EUR", hlx.curves.DiscountCurve.flat(V, 0.024))
        .with_projection(IDX, hlx.curves.DiscountCurve.flat(V, 0.03))
        .with_cap_vols("EUR", hlx.vols.RateVolSurface([0.25, 5.0], [0.25, 1.0], [[vol] * 2] * 2, "normal"))
    )


def _coupon(lower, upper):
    return hlx.legs.range_accrual_coupon(
        "EUR", D(2026, 4, 1), D(2026, 7, 1), D(2026, 7, 1), notional=1e6, fixed_rate=0.05,
        day_count="ACT/360", index=IDX, lower=lower, upper=upper,
    )


def test_a_leg_of_range_accruals_declares_what_it_reads_and_prices():
    leg = hlx.Leg([_coupon(0.025, 0.035)], "receive", "EUR")
    needs = leg.market_data_needs()
    assert ("projection", IDX) in needs and ("cap_vol", "EUR") in needs
    table = leg.cashflow_records(_market())
    assert table["kind"] == ["RangeAccrual"]
    assert 0.0 < table["rate"][0] < 0.05
    everywhere = hlx.Leg([_coupon(-0.5, 0.5)], "receive", "EUR").cashflow_records(_market())
    assert everywhere["rate"][0] == pytest.approx(0.05, abs=1e-12)


def test_a_strip_and_the_refusals():
    sched = hlx.dates.schedule(D(2026, 4, 1), D(2027, 4, 1), "3M", hlx.Calendar("EUTA"))
    pays = [end for _, end in sched.periods()]
    strip = hlx.legs.range_accrual_coupons(
        sched, pays, "EUR", notional=1e6, fixed_rate=0.05, day_count="ACT/360", index=IDX, lower=0.02,
    )
    assert [c.kind() for c in strip] == ["RangeAccrual"] * 4
    with pytest.raises(ValueError, match="lower bound, an upper, or both"):
        _coupon(None, None)
    with pytest.raises(ValueError, match="above its upper"):
        _coupon(0.04, 0.03)
    with pytest.raises(ValueError, match="registered term index"):
        hlx.legs.range_accrual_coupon(
            "EUR", D(2026, 4, 1), D(2026, 7, 1), D(2026, 7, 1), notional=1e6, fixed_rate=0.05,
            day_count="ACT/360", index="EUR-ESTR", lower=0.02,
        )
    with pytest.raises(Exception, match="cap vol"):
        hlx.Leg([_coupon(0.02, None)], "receive", "EUR").npv(
            hlx.MarketContext(V)
            .with_discount("EUR", hlx.curves.DiscountCurve.flat(V, 0.024))
            .with_projection(IDX, hlx.curves.DiscountCurve.flat(V, 0.03))
        )


def test_partitioned_ranges_and_ratchet_resets():
    def price(lo, hi):
        return hlx.Leg([_coupon(lo, hi)], "receive", "EUR").npv(_market())

    assert price(0.01, 0.03) + price(0.03, 0.05) == pytest.approx(price(0.01, 0.05))
    rates = hlx.models.ratchet_rates(0.03, 0.005, 0.003, [0.09, -0.02, 0.033])
    assert rates == pytest.approx([0.035, 0.032, 0.033])
    coupon = hlx.legs.ibor_coupon("EUR", D(2026, 4, 1), D(2026, 7, 1), D(2026, 7, 1),
                                  notional=1e6, index=IDX, day_count="ACT/360")
    leg = hlx.Leg([coupon], "receive", "EUR")
    reset = leg.with_ratchet(0.03, 0.005, 0.003)
    assert reset.npv(_market()) == pytest.approx(leg.with_collar(0.035, 0.027).npv(_market()))
    with pytest.raises(ValueError):
        reset.with_ratchet(0.03, 0.005, 0.003)
    with pytest.raises(ValueError):
        hlx.models.ratchet_rates(0.03, -0.01, 0.01, [])


def test_ratchet_float_limit_call_order_and_negative_rates():
    import math

    model = hlx.models.Gaussian2(0.03, 0.20, 0.012, 0.007, -0.5)
    dates = [V + datetime.timedelta(days=365*i) for i in range(1, 5)]
    periods = [(1., 1e6, 0.02, None)] * 3
    curve = hlx.curves.DiscountCurve.flat(V, -0.005)
    pv, error = model.ratchet_swap(curve, dates, periods, (0., 1., 1.), paths=65536)
    df = lambda i: math.exp(0.005 * i)
    exact = 1e6 * (df(1) - df(4) - 0.02 * sum(df(i) for i in range(2, 5)))
    assert 0 < error and abs(pv - exact) < 5 * error
    limits = (0.025, 0.006, 0.004)
    base = model.ratchet_swap(curve, dates, periods, limits)[0]
    calls = [(1., 1e6, 0.02, 0.)] * 3
    holder = model.ratchet_swap(curve, dates, calls, limits)[0]
    issuer = model.ratchet_swap(curve, dates, calls, limits, callable_by="counterparty")[0]
    assert issuer < base < holder
    with pytest.raises(hlx.PricingError):
        model.ratchet_swap(curve, dates, periods[:-1], limits)


def test_range_accrual_weekend_and_inclusive_printed_bounds():
    friday = D(2026, 4, 10)
    monday = D(2026, 4, 13)
    coupon = hlx.legs.range_accrual_coupon(
        "EUR", friday, D(2026, 4, 15), D(2026, 4, 17), notional=1e6, fixed_rate=0.05,
        day_count="ACT/360", index=IDX, lower=0.02, upper=0.04,
    )
    as_of = D(2026, 4, 16)
    curve = hlx.curves.DiscountCurve.flat(as_of, 0.0)
    m = (hlx.MarketContext(as_of).with_discount("EUR", curve).with_projection(IDX, curve)
         .with_cap_vols("EUR", hlx.vols.RateVolSurface([0.25, 5.0], [0.25, 1.0], [[0.008]*2]*2, "normal"))
         .with_fixings([(IDX, friday, 0.02), (IDX, monday, 0.04), (IDX, D(2026, 4, 14), 0.05)]))
    # Friday's print also covers Saturday and Sunday.
    assert hlx.Leg([coupon], "receive", "EUR").npv(m) == pytest.approx(1e6 * 0.05 * 4 / 360)


def test_future_range_weights_against_normal_probabilities():
    from math import sqrt
    from statistics import NormalDist

    friday, end = D(2026, 4, 10), D(2026, 4, 15)
    coupon = hlx.legs.range_accrual_coupon(
        "EUR", friday, end, end, notional=1e6, fixed_rate=0.05, day_count="ACT/360",
        index=IDX, lower=-0.002, upper=0.005, gap=1e-7,
    )
    zero = hlx.curves.DiscountCurve.flat(V, 0.)
    m = _market().with_projection(IDX, zero).with_discount("EUR", zero)
    value = hlx.Leg([coupon], "receive", "EUR").npv(m)
    expected = 0.
    for offset, count in [(0, 3), (3, 1), (4, 1)]:
        sigma = 0.008 * sqrt(((friday - V).days + offset) / 365)
        law = NormalDist(0, sigma)
        expected += count * (law.cdf(0.005) - law.cdf(-0.002))
    assert value == pytest.approx(expected * 1e6 * 0.05 / 360, abs=1e-5)


def test_g2_single_ratchet_against_discount_bond_options():
    import math
    from statistics import NormalDist

    # A one-year limited reset is a forward less a call plus a put.
    model = hlx.models.Gaussian2(0.03, 0.25, 0.012, 0.008, -0.4)
    dates = [V + datetime.timedelta(days=365*i) for i in (2, 3)]
    curve = hlx.curves.DiscountCurve.flat(V, 0.03)
    value, se = model.ratchet_swap(curve, dates, [(1., 1e6, 0., None)], (0.03, 0.003, 0.01), paths=131072)

    def integral(k, t):
        return -math.expm1(-k*t)/k

    x, y = 0.012 * integral(0.03, 1.), 0.008 * integral(0.25, 1.)
    sd = math.sqrt(x*x*integral(0.06, 2.) + y*y*integral(0.50, 2.) - 0.8*x*y*integral(0.28, 2.))
    start, end = math.exp(-0.06), math.exp(-0.09)
    normal = NormalDist()

    def option(strike, sign):
        cost = (1 + strike)*end
        d = math.log(start / cost)/sd + sd/2
        return sign*(start*normal.cdf(sign*d) - cost*normal.cdf(sign*(d-sd)))

    expected = 1e6*(start - end - option(0.033, 1) + option(0.02, -1))
    assert 0 < se < 30
    assert abs(value - expected) < 5 * se
