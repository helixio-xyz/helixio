"""A tranche's recovery floor and copula degrees of freedom from the market.

`recovery_floor="Market"` and
`factor_dof="Market", idiosyncratic_dof="Market"` on `products.cdo_tranche`
are Rust's `on_market_recovery_floor` / `on_market_copula_dof`. They read
`MarketContext.with_recovery_floor` / `with_copula_dof`, which are keyed by
the index id the base correlation uses, and carry risk rows. Scenarios move
them through `recovery_floor(INDEX)`, `factor_dof(INDEX)` and
`idiosyncratic_dof(INDEX)`.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import pytest

import helixio as hlx

from support import TRADE, credit_market, risk_pair

POOL = 10_000_000.0
INDEX = "CDX.NA.IG.46v1"


def tranche(attach, detach, **kwargs):
    return hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=0.01, **kwargs
    )


def market(floor=0.15, factor=3.5, idiosyncratic=5.0):
    skew = hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)])
    return (
        credit_market(INDEX, 0.012)
        .with_base_correlation(INDEX, skew)
        .with_recovery_floor(INDEX, floor)
        .with_copula_dof(INDEX, factor, idiosyncratic)
    )


ON_MARKET = {"recovery_floor": "Market", "factor_dof": "Market", "idiosyncratic_dof": "Market"}
CONTRACT = {"recovery_floor": 0.15, "factor_dof": 3.5, "idiosyncratic_dof": 5.0}


def test_market_held_is_contract_held():
    m = market()
    on_market, contract = tranche(0.03, 0.07, **ON_MARKET), tranche(0.03, 0.07, **CONTRACT)
    assert on_market.npv(m) == pytest.approx(contract.npv(m), rel=1e-15)
    assert m.recovery_floor(INDEX) == 0.15
    assert m.copula_dof(INDEX) == (3.5, 5.0)
    needs = on_market.market_data_needs()
    assert ("recovery_floor", INDEX) in needs and ("copula_dof", INDEX) in needs
    assert ("recovery_floor", INDEX) in m.contents() and ("copula_dof", INDEX) in m.contents()


def test_the_rows_are_the_bumps():
    t = tranche(0.03, 0.07, **ON_MARKET)
    _, risk = risk_pair(hlx.Book().add("T", t, 1.0), market())
    rows = dict(zip(risk["input"], risk["value"]))
    for label, bumped, h in [
        (f"recovery floor {INDEX}", lambda x: market(floor=0.15 + x), 1e-6),
        (f"factor dof {INDEX}", lambda x: market(factor=3.5 + x), 1e-5),
        (f"idiosyncratic dof {INDEX}", lambda x: market(idiosyncratic=5.0 + x), 1e-5),
    ]:
        fd = (t.npv(bumped(h)) - t.npv(bumped(-h))) / (2 * h)
        assert rows[label] == pytest.approx(fd, rel=1e-6), label
    _, contract_risk = risk_pair(hlx.Book().add("T", tranche(0.03, 0.07, **CONTRACT), 1.0), market())
    assert not [k for k in contract_risk["input"] if "dof" in k or "recovery floor" in k]


def test_a_scenario_moves_a_mark():
    t = tranche(0.03, 0.07, **ON_MARKET)
    m = market()
    assert t.npv(m.under(hlx.Scenario("s").shift(f"factor_dof({INDEX})", 0.5))) == t.npv(market(factor=4.0))
    assert t.npv(m.under(hlx.Scenario("s").shift(f"recovery_floor({INDEX})", 0.05))) == t.npv(
        market(floor=0.2)
    )
    with pytest.raises(ValueError, match=r"factor_dof\(CDX.NA.IG.46v1\)"):
        m.under(hlx.Scenario("s").shift(f"factor_dof({INDEX})", -1.5))


def test_the_marks_are_refused_by_name():
    bare = credit_market(INDEX, 0.012).with_base_correlation(INDEX, hlx.curves.BaseCorrelation.flat(0.3))
    with pytest.raises(hlx.MissingMarketInputError, match="recovery floor"):
        tranche(0.0, 0.03, recovery_floor="Market").npv(bare)
    with pytest.raises(hlx.MissingMarketInputError, match="copula degrees of freedom"):
        tranche(0.0, 0.03, factor_dof="Market", idiosyncratic_dof="Market").npv(bare)
    with pytest.raises(hlx.PricingError):
        bare.recovery_floor(INDEX)
    with pytest.raises(ValueError, match=r"\[0, 1\)"):
        bare.with_recovery_floor(INDEX, 1.0)
    with pytest.raises(ValueError, match=r"\(2, ∞\)"):
        bare.with_copula_dof(INDEX, 2.0, 4.0)
    with pytest.raises(ValueError, match="not one of each"):
        tranche(0.0, 0.03, factor_dof="Market", idiosyncratic_dof=4.0)
    # The word is read in any case; a different word is refused naming it.
    with pytest.raises(ValueError, match="Market"):
        tranche(0.0, 0.03, recovery_floor="mkt")
