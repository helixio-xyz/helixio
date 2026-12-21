"""A total return swap on a basket of bonds, through the package.

`bond_basket_total_return_swap` takes
`(FixedRateBond, weight, initial_price)` triples and prices as the weighted
sum of the single-bond swaps.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

VALUATION = datetime.date(2026, 1, 1)
DATES = [datetime.date(2028, 1, 1), datetime.date(2038, 1, 1)]
NOTIONAL = 1_000_000.0
REPO = "UST-5Y"


def resets() -> list[datetime.date]:
    dates, y, m = [], 2026, 1
    while (y, m) <= (2029, 1):
        dates.append(datetime.date(y, m, 1))
        m += 3
        if m > 12:
            m, y = m - 12, y + 1
    return dates


def market() -> hlx.MarketContext:
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, DATES))
        .with_repo_curve(REPO, flat_curve(VALUATION, 0.035, DATES))
    )


def bond(coupon: float, maturity: datetime.date) -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond("USD", VALUATION, maturity, coupon=coupon, frequency="12M", day_count="30/360", face=100.0)


def test_the_basket_swap_prices_as_the_weighted_sum():
    a, b = bond(0.05, datetime.date(2031, 1, 1)), bond(0.03, datetime.date(2030, 1, 1))
    basket = hlx.products.bond_basket_total_return_swap([{"bond": a, "weight": 0.6, "initial_price": 101.0}, {"bond": b, "weight": 0.4, "initial_price": 97.5}], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    assert basket.product().code() == "BondTotalReturnSwap"
    alone_a = hlx.products.bond_total_return_swap(a, notional=NOTIONAL, initial_price=101.0, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    alone_b = hlx.products.bond_total_return_swap(b, notional=NOTIONAL, initial_price=97.5, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    m = market()
    assert abs(basket.npv(m) - (0.6 * alone_a.npv(m) + 0.4 * alone_b.npv(m))) < 1e-6
    assert abs(basket.par_spread(m)) < 1.0


def test_an_empty_basket_is_refused():
    with pytest.raises(ValueError, match="constituent"):
        hlx.products.bond_basket_total_return_swap([], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO)


def test_a_constituent_may_carry_its_own_repo():
    a, b = bond(0.05, datetime.date(2031, 1, 1)), bond(0.03, datetime.date(2030, 1, 1))
    own = "UST-10Y"
    basket = hlx.products.bond_basket_total_return_swap(
        [{"bond": a, "weight": 0.6, "initial_price": 101.0}, {"bond": b, "weight": 0.4, "initial_price": 97.5, "repo_key": own}], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004
    )
    m = market().with_repo_curve(own, flat_curve(VALUATION, 0.05, DATES))
    alone_a = hlx.products.bond_total_return_swap(a, notional=NOTIONAL, initial_price=101.0, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    alone_b = hlx.products.bond_total_return_swap(b, notional=NOTIONAL, initial_price=97.5, reset_schedule=resets(), repo_key=own, funding_margin=0.004)
    assert abs(basket.npv(m) - (0.6 * alone_a.npv(m) + 0.4 * alone_b.npv(m))) < 1e-6
    # The package curve is the repo need; the constituents' carry curves are
    # the repo basket, in basket order.
    needs = basket.market_data_needs()
    assert ("repo", REPO) in needs
    assert [k for kind, k in needs if kind == "repo_basket"] == [REPO, own]
    # Without the named curve the constituent is carried on the package curve.
    on_package = hlx.products.bond_basket_total_return_swap(
        [{"bond": a, "weight": 0.6, "initial_price": 101.0}, {"bond": b, "weight": 0.4, "initial_price": 97.5}], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004
    )
    assert abs(basket.npv(market()) - on_package.npv(market())) < 1e-6
    assert abs(basket.npv(m) - on_package.npv(m)) > 1e-3


def test_a_tagged_constituent_survives_or_settles():
    a, b = bond(0.05, datetime.date(2031, 1, 1)), bond(0.03, datetime.date(2030, 1, 1))
    with_credit_curve = hlx.products.bond_basket_total_return_swap([{"bond": a, "weight": 0.6, "initial_price": 101.0}, {"bond": b, "weight": 0.4, "initial_price": 97.5, "issuer": "ACME/SeniorUnSec/XR14/USD"}], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    plain = hlx.products.bond_basket_total_return_swap([{"bond": a, "weight": 0.6, "initial_price": 101.0}, {"bond": b, "weight": 0.4, "initial_price": 97.5}], notional=NOTIONAL, reset_schedule=resets(), repo_key=REPO, funding_margin=0.004)
    assert ("credit_basket", "ACME/SeniorUnSec/XR14/USD") in with_credit_curve.market_data_needs()
    certain = market().with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(VALUATION, 0.0), 0.4)
    risky = market().with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(VALUATION, 0.05), 0.4)
    assert abs(with_credit_curve.npv(certain) - plain.npv(certain)) < 1e-6
    assert with_credit_curve.npv(risky) < plain.npv(risky) - 1.0
    with pytest.raises(hlx.PricingError):
        with_credit_curve.npv(market())
