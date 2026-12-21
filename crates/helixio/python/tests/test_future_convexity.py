"""A rate future's convexity under Hull-White, from Python.

`Instrument.with_hull_white_convexity` models the
futures rate from the forward on the market's Hull-White parameters; with no
volatility it is the forward. An overnight contract takes the same call: a
compounded one (SR3) grows its strip in arrears, an averaged one (SR1) adds
each print's convexity. The overnight exponent is held to quadrature in the
Rust tests.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)


def market(sigma: float) -> hlx.MarketContext:
    pillars = [D(2027, 1, 4), D(2033, 1, 6)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-3M", flat_curve(VALUATION, 0.027, pillars))
        .with_hull_white("EUR", mean_reversion=0.03, sigma=sigma)
    )


def future(code: str = "EUR-EURIBOR-3M-FUT") -> hlx.Instrument:
    return hlx.templates.get(code).rate_future(
        accrual_start=D(2028, 1, 3), accrual_end=D(2028, 4, 3), contracts=10.0, traded_price=97.0
    )


def test_the_modelled_rate_sits_above_the_forward():
    stated, modelled = future(), future().with_hull_white_convexity()
    m = market(0.01)
    assert modelled.par_rate(m) > stated.par_rate(m)
    assert modelled.par_rate(market(0.0)) == pytest.approx(stated.par_rate(m), abs=1e-15)
    assert ("hull_white", "EUR") in modelled.market_data_needs()


def test_the_bias_is_reference():
    assert hlx.rates.hull_white_convexity_bias(94.0, 2.0, 2.25, 0.01, 0.03) == pytest.approx(
        0.00023797936376073633, abs=1e-15
    )


def usd_market(sigma: float) -> hlx.MarketContext:
    pillars = [D(2027, 1, 4), D(2033, 1, 6)]
    curve = flat_curve(VALUATION, 0.038, pillars)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_hull_white("USD", mean_reversion=0.03, sigma=sigma)
    )


@pytest.mark.parametrize("code", ["USD-SOFR-3M-FUT", "USD-SOFR-1M-FUT"])
def test_an_overnight_contract_takes_the_same_call(code: str):
    stated = hlx.templates.get(code).rate_future(
        accrual_start=D(2028, 3, 15), accrual_end=D(2028, 6, 21), contracts=1.0, traded_price=96.0
    )
    modelled = stated.with_hull_white_convexity()
    m = usd_market(0.01)
    assert modelled.par_rate(m) > stated.par_rate(m)
    assert modelled.par_rate(usd_market(0.0)) == pytest.approx(stated.par_rate(m), abs=1e-15)
    assert ("hull_white", "USD") in modelled.market_data_needs()


def test_the_convexity_adjustment_reads_directly():
    m = market(0.01)
    stated, modelled = future(), future().with_hull_white_convexity()
    adjustment = hlx.rates.futures_convexity(modelled, m)
    gap = (hlx.rates.futures_price(stated, m) - hlx.rates.futures_price(modelled, m)) / 100.0
    assert adjustment > 0.0
    assert adjustment == pytest.approx(gap, abs=1e-14)
    assert hlx.rates.futures_convexity(stated, m) == 0.0
    spread = hlx.templates.get("EUR-EURIBOR-3M-FUT").rate_future_contract(
        2028, 3, contracts=10.0, traded_price=97.0, convexity_adjustment=0.0002
    )
    assert hlx.rates.futures_convexity(spread, m) == pytest.approx(0.0002, abs=1e-15)


def test_another_product_is_refused_by_name():
    swap = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(
        datetime.date(2026, 9, 25), "2Y", fixed_rate=0.04, notional=1e6, side="receiver"
    )
    with pytest.raises(ValueError, match="with_hull_white_convexity takes a RateFuture"):
        swap.with_hull_white_convexity()
