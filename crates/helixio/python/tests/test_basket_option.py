"""Synthetic one-year joint lognormal prices in USD."""

import datetime as dt
import math
from statistics import NormalDist

import numpy as np
import pytest

import helixio as hlx

from support import risk_pair

TODAY = dt.date(2026, 1, 1)
EXPIRY = dt.date(2027, 1, 1)
A = dict(name="A", currency="USD", weight=1., volatility=.2, yield_rate=0.)
B = dict(A, name="B", volatility=.3)
N = NormalDist().cdf


def market(b=95., today=TODAY):
    return (hlx.MarketContext(today)
            .with_discount("USD", hlx.curves.DiscountCurve(today, [(dt.date(2028, 1, 1), 1.)]))
            .with_equity_spot("A", 100.).with_equity_spot("B", b))


def option(payoff, strike=0., rho=.4, assets=(A, B), kind="call", trigger=None, matrix=None):
    return hlx.products.basket_option(
        list(assets), "USD", expiry=EXPIRY, kind=kind, strike=strike, payoff=payoff,
        correlations=matrix or [[1., rho], [rho, 1.]], trigger=trigger,
    )


def test_margrabe_and_triggered_option_against_simulation():
    x, z = np.random.default_rng(130).standard_normal((2, 300_000))
    a = 100 * np.exp(.2*x - .02)
    b = 95 * np.exp(.3*(.4*x + math.sqrt(.84)*z) - .045)
    exchange = option("exchange")
    for product, samples in [
        (exchange, np.maximum(a-b, 0)),
        (option("correlation", 97, trigger=100), (a > 100)*np.maximum(b-97, 0)),
        (option("correlation", 97, kind="put", trigger=100), (a < 100)*np.maximum(97-b, 0)),
    ]:
        se = samples.std(ddof=1) / math.sqrt(len(a))
        pv = product.npv(market())
        print(pv, samples.mean(), se)
        assert abs(pv - samples.mean()) < (1 if product is exchange else 3) * se


@pytest.mark.parametrize("rho", [-1., 1.])
def test_exchange_limits(rho):
    sd = abs(.2 - rho*.3)
    assert option("exchange", rho=rho).npv(market(100)) == pytest.approx(
        100*(2*N(sd/2)-1), abs=1e-11)


def test_identical_and_scaled():
    same = [A, dict(A, name="B")]
    vanilla = 100*(2*N(.1)-1)
    assert option("exchange", 0, 1, same).npv(market(100)) == 0
    for payoff in ("best_of", "worst_of"):
        assert option(payoff, 100, 1, same).npv(market(100)) == pytest.approx(vanilla)
    single = [dict(A, weight=2.)]
    padded = [dict(B, weight=0., name="absent"), *single]
    assert option("basket", 200, assets=padded).npv(market()) == pytest.approx(2*vanilla)
    assert option("basket", 200, assets=single, matrix=[[1.]]).npv(market()) == pytest.approx(2*vanilla)


def test_spread_and_joint_limits():
    spread = option("spread", 5)
    assert spread.npv(market()) == option("basket", 5, assets=[A, dict(B, weight=-1.)]).npv(market())
    assert spread.npv(market(today=EXPIRY)) == 0.
    vanilla = 100*(2*N(.15)-1)
    assert option("correlation", 100, 0, trigger=100).npv(market(100)) == pytest.approx(N(-.1)*vanilla)
    assert option("correlation", 100, -1, trigger=100).npv(market(100)) == 0.


def test_inputs():
    for rho in (-1.001, 1.001, math.nan):
        with pytest.raises(ValueError, match="correlation"):
            option("exchange", rho=rho)
    with pytest.raises(ValueError, match="currency"):
        option("spread", assets=[A, dict(B, currency="EUR")])
    with pytest.raises(ValueError, match="trigger"):
        option("correlation")
    with pytest.raises(ValueError, match="positive semidefinite"):
        option("basket", assets=[A, B, dict(B, name="C")],
               matrix=[[1., .9, .9], [.9, 1., -.9], [.9, -.9, 1.]])


def test_three_assets_and_zero_weight_projection():
    three = [A, dict(A, name="C", weight=0.), B]
    matrix = [[1., .2, .4], [.2, 1., .1], [.4, .1, 1.]]
    price = option("basket", 195, assets=three, matrix=matrix).npv(market())
    assert price == option("basket", 195).npv(market())
    # A singular but valid three-name matrix, with the third shock equal to A.
    three[1]["weight"] = 1.
    singular = [[1., .4, 1.], [.4, 1., .4], [1., .4, 1.]]
    assert option("basket", 250, assets=three, matrix=singular).npv(
        market().with_equity_spot("C", 60.)) > 0.


def test_fx_units_and_foreign_carry():
    # Exchange 100 EUR for 80 GBP, both quoted in USD. No FX conversion.
    eur = dict(A, name="EURUSD", weight=100., yield_rate=.02)
    gbp = dict(B, name="GBPUSD", weight=80., yield_rate=.03)
    m = market().with_equity_spot("EURUSD", 1.10).with_equity_spot("GBPUSD", 1.25)
    a, b = 110 * math.exp(-.02), 100 * math.exp(-.03)
    sd = math.sqrt(.2**2 + .3**2 - 2*.4*.2*.3)
    d = math.log(a/b) / sd + sd/2
    call = option("exchange", assets=[eur, gbp]).npv(m)
    put = option("exchange", assets=[eur, gbp], kind="put").npv(m)
    assert call == pytest.approx(a*N(d) - b*N(d-sd), abs=1e-11)
    assert call - put == pytest.approx(a-b, abs=1e-11)


@pytest.mark.parametrize("payoff,strike,trigger", [
    ("exchange", 0., None), ("correlation", 97., 100.), ("best_of", 100., None),
])
def test_spot_deltas(payoff, strike, trigger):
    m = market()
    product = option(payoff, strike, trigger=trigger)
    _, rows = risk_pair(hlx.Book().add("OPT", product, 1.), m)
    risk = dict(rows.to_rows())
    for name, spot in [("A", 100.), ("B", 95.)]:
        for h in (.0001, .00005):
            up = product.npv(m.with_equity_spot(name, spot+h))
            down = product.npv(m.with_equity_spot(name, spot-h))
            assert risk[f"equity spot {name}"] == pytest.approx((up-down)/(2*h), abs=1e-8)
