"""Synthetic contractual limits, full-tree pricing and model error checks."""

import math
import pickle
from datetime import date
from statistics import NormalDist

import pytest

import helixio as h

START = date(2026, 5, 21)
END = date(2027, 5, 21)
flat = h.curves.DiscountCurve.flat


def test_fx_exotics_and_settlement_curve():
    underlying = (
        h.MarketContext(START)
        .with_discount("USD", flat(START, 0.0))
        .with_discount("EUR", flat(START, 0.0))
        .with_fx_rates([("EUR", "USD", 1.2)])
        .with_fx_vols(h.vols.FxVolSurface("EUR", "USD", START, [(END, 0.16, 0.0, 0.0)]))
    )
    m = underlying.with_discount("GBP", flat(START, 0.03))
    args = dict(base_amount=25000.0, strike=1.2, expiry=END)
    for product, parity in [
        (h.products.fx_digital, 25000.0),
        (h.products.fx_geometric_asian, 25000.0 * 1.2 * math.expm1(-(0.16**2) / 12)),
    ]:
        call, put = [
            product("EUR", "USD", kind=side, **args) for side in ("call", "put")
        ]
        assert call.product() == h.products.ProductKind.FxExotic
        assert pickle.loads(pickle.dumps(call)).npv(m) == call.npv(m)
        if product == h.products.fx_digital:
            assert call.npv(m) == pytest.approx(25000.0 * NormalDist().cdf(-0.08))
            assert call.npv(m) + put.npv(m) == pytest.approx(parity)
        else:
            assert call.npv(m) - put.npv(m) == pytest.approx(parity)

    def quanto(side, rho):
        return h.products.fx_quanto(
            "EUR",
            "USD",
            kind=side,
            settlement="GBP",
            conversion=0.75,
            cross_vol=0.12,
            correlation=rho,
            **args,
        )

    expected = 0.75 * 25000 * math.exp(-0.03) * 1.2 * math.expm1(-0.6 * 0.12 * 0.16)
    assert quanto("call", 0.6).npv(m) - quanto("put", 0.6).npv(m) == pytest.approx(
        expected
    )
    with pytest.raises(h.HelixError):
        quanto("call", 0.6).npv(underlying)
    with pytest.raises((ValueError, h.HelixError)):
        quanto("put", 1.01)


def test_lattice_credit_and_exercise():
    bond = h.products.fixed_rate_bond(
        "USD", START, END, coupon=0.0, frequency="6M", day_count="30/360", face=100.0
    )

    def trade(spread, **kw):
        return h.products.lattice_convertible(
            bond,
            equity="SYN",
            conversion_ratio=2.0,
            conversion_start=START,
            credit_spread=spread,
            steps=128,
            **kw,
        )

    def market(stock):
        vol = h.vols.FutureOptionVolSurface(START, [END], [50.0], [[0.22]], "lognormal")
        return (
            h.MarketContext(START)
            .with_discount("USD", flat(START, 0.04))
            .with_equity_spot("SYN", stock)
            .with_equity_vols("SYN", vol)
        )

    # At this spot even the top terminal node redeems for cash.
    assert trade(0.018).npv(market(0.01)) == pytest.approx(
        100 / (1 + 0.058 / 128) ** 128
    )
    m = market(47.0)
    plain = trade(0.012)
    assert pickle.loads(pickle.dumps(plain)).npv(m) == plain.npv(m)
    assert plain.npv(m) < trade(0.0).npv(m)
    assert trade(0.012, calls=[("2026-11-21", 95.0)]).npv(m) < plain.npv(m)
    assert trade(0.012, puts=[("2026-11-21", 105.0)]).npv(m) > plain.npv(m)
    with pytest.raises((ValueError, h.HelixError)):
        trade(-0.01)
    with pytest.raises((ValueError, h.HelixError)):
        trade(0.01, calls=[(END, 90.0)])


def test_stochastic_mortgage_against_explicit_paths():
    # Three monthly payments with scheduled and voluntary principal.
    # The two possible first shocks change the second month's opening incentive.
    pool = h.products.mortgage_pool(
        "USD",
        START,
        original_months=3,
        remaining_months=3,
        original_balance=100.0,
        wac=0.06,
        pass_through=0.05,
        cpr=0.02,
    )
    curve = flat(START, 0.035)
    model = dict(volatility=0.015, margin=0.021, response=6.0)
    spread = 0.006

    def explicit(shifts, margin=0.021):
        paths = [(1.0, 100.0, 0)]
        prev = 0.0
        price = 0.0
        for month in range(3):
            time = (date(2026, 6 + month, 21) - START).days / 365
            dt = time - prev
            shock = 0.015 / math.sqrt(12)
            norm = sum(q * math.exp(-j * shock * dt) for q, _, j in paths)
            a = math.log(norm * math.exp((0.035 + shifts[month]) * time)) / dt
            children = []
            for q, balance, j in paths:
                rate = a + j * shock
                q *= math.exp(-rate * dt)
                payment = balance * 0.005 / (1 - 1.005 ** (month - 3))
                cpr = 0.02 + 6 * max(0, 0.06 - rate - margin)
                left = (balance * 1.005 - payment) * (1 - cpr) ** (1 / 12)
                price += (
                    q * (balance * (1 + 0.05 / 12) - left) * math.exp(-spread * time)
                )
                children.extend((q / 2, left, j + k) for k in [-1, 1])
            paths = children
            prev = time
        return price

    price = explicit([0.0] * 3)
    bump = 0.0001
    # First and last payment are keys. July lies 30 days into the 61-day interval.
    risk = h.bonds.mortgage_oas_risk(
        pool, curve, spread, keys=[31 / 365, 92 / 365], bump=bump, **model
    )
    for sign, column in [(-1, "price_down"), (1, "price_up")]:
        x = sign * bump
        expected = [
            explicit([x, x, x]),
            explicit([x, x * 31 / 61, 0]),
            explicit([0, x * 30 / 61, x]),
            explicit([0, 0, 0], 0.021 + x),
        ]
        assert risk[column] == pytest.approx(expected, abs=1e-10)
    for kwargs in [
        dict(keys=[1, 1]),
        dict(keys=[2, 1]),
        dict(keys=[0]),
        dict(keys=[math.nan]),
        dict(bump=0),
        dict(bump=math.inf),
    ]:
        with pytest.raises(ValueError):
            h.bonds.mortgage_oas_risk(pool, curve, spread, **kwargs)
    assert h.bonds.mortgage_price_at_oas(pool, curve, spread, **model) == pytest.approx(
        price, abs=1e-10
    )
    assert h.bonds.mortgage_oas(pool, curve, price, **model) == pytest.approx(
        spread, abs=1e-10
    )
    assert h.bonds.mortgage_wal(pool, START) == h.bonds.mortgage_wal(
        pickle.loads(pickle.dumps(pool)), START
    )


def test_convertible_retains_coupon_at_conversion_and_handles_maturity():
    # Two periods of 2 per 100. At maturity the holder takes 150 in stock
    # and keeps the coupon. At 1% volatility every terminal node converts.
    bond = h.products.fixed_rate_bond(
        "USD", START, END, coupon=0.04, frequency="6M", day_count="30/360", face=200.0
    )
    note = h.products.lattice_convertible(
        bond, equity="SYN", conversion_ratio=1.5, conversion_start=END, steps=64
    )

    def context(today):
        vol = h.vols.FutureOptionVolSurface(
            today, [date(2028, 5, 21)], [100.0], [[0.01]], "lognormal"
        )
        return (
            h.MarketContext(today)
            .with_discount("USD", flat(today, 0.0))
            .with_equity_spot("SYN", 100.0)
            .with_equity_vols("SYN", vol)
        )

    assert note.npv(context(START)) == pytest.approx(308.0)
    assert note.npv(context(END)) == 0.0
    with pytest.raises(h.HelixError):
        note.npv(h.MarketContext(START).with_discount("USD", flat(START, 0.0)))
