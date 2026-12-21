"""A cross-currency asset swap through the package: a EUR bond against USD
SOFR, par-par or on proceeds at a contract EURUSD. On one curve at a spot equal to the rate it
is the single-currency package in dollars, and its par spread zeroes it."""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 1, 1)
START = D(2026, 2, 2)


def flat(zero):
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    return hlx.curves.DiscountCurve(
        VALUATION, [(d, math.exp(-zero * (d - VALUATION).days / 365.0)) for d in dates]
    )


def euro_bond():
    bond = hlx.products.fixed_rate_bond(
        "EUR", D(2026, 1, 1), D(2031, 1, 1), coupon=0.03, frequency="Annual", day_count="30/360"
    )
    return hlx.products.callable_bond(bond, [])


def package(**kw):
    return hlx.products.asset_swap(
        euro_bond(), START, "USD-SOFR", "6M", notional=1e7, dirty_price=98.5, **kw
    )


def test_on_one_curve_at_its_rate_it_is_the_package_in_dollars():
    c = flat(0.04)
    cross_market = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_discount("EUR", c, collateral="USD")
        .with_projection("USD-SOFR", c)
        .with_fx_rates([("EUR", "USD", 1.10)])
    )
    single_market = hlx.MarketContext(VALUATION).with_discount("EUR", c).with_projection("USD-SOFR", c)
    cross = package(spread=0.005, fx_rate=1.10)
    assert cross.product().code() == "CrossCurrencyAssetSwap"
    assert cross.npv_currency() == "USD"
    assert cross.npv(cross_market) == pytest.approx(1.10 * package(spread=0.005).npv(single_market), abs=1e-6)
    par = cross.par_spread(cross_market)
    assert package(spread=par, fx_rate=1.10).npv(cross_market) == pytest.approx(0.0, abs=1e-6)
    proceeds = package(spread=0.005, fx_rate=1.10, kind="proceeds")
    assert proceeds.npv(cross_market) == pytest.approx(
        1.10 * package(spread=0.005, kind="proceeds").npv(single_market), abs=1e-6
    )
    assert proceeds.npv(cross_market) != pytest.approx(cross.npv(cross_market), abs=1.0)
