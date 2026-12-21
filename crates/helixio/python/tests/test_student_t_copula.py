"""The double-t copula from Python.

`factor_dof=` with `idiosyncratic_dof=` on
`products.cdo_tranche`, `products.nth_to_default_swap` and the kernels
`credit.expected_tranche_loss` / `credit.basket_survival_probability` is
Rust's `Copula::StudentT` (`with_student_t` on the products): the Hull-White
double-t, the factor and each name Student-t scaled to unit variance.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import pytest

import helixio as hlx

from support import TRADE, credit_market

POOL = 10_000_000.0
T4 = {"factor_dof": 4.0, "idiosyncratic_dof": 4.0}


def tranche(attach, detach, **kwargs):
    return hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=0.01, **kwargs
    )


def flat_market(rho):
    flat = hlx.curves.BaseCorrelation([(0.03, rho), (0.15, rho)])
    return credit_market("CDX.NA.IG.46", 0.012).with_base_correlation("CDX.NA.IG.46v1", flat)


def test_the_t_moves_loss_to_the_senior_tranches():
    m = flat_market(0.3)
    assert tranche(0.15, 0.30, **T4).par_rate(m) > tranche(0.15, 0.30).par_rate(m)
    assert tranche(0.03, 0.07, **T4).par_rate(m) < tranche(0.03, 0.07).par_rate(m)
    # The whole structure is copula-free.
    assert tranche(0.0, 1.0, **T4).npv(m) == pytest.approx(tranche(0.0, 1.0).npv(m), rel=1e-9)
    # The kernel reads the same ordering.
    etl = hlx.credit.expected_tranche_loss
    assert etl(0.05, 0.6, 0.15, 0.3, 0.3, **T4) > etl(0.05, 0.6, 0.15, 0.3, 0.3)
    assert etl(0.05, 0.6, 0.03, 0.07, 0.3, **T4) < etl(0.05, 0.6, 0.03, 0.07, 0.3)


def test_a_t_basket_prices_and_its_kernel_agrees():
    m = (
        credit_market("A", 0.008)
        .with_credit_curve("B/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40)
        .with_credit_curve("C/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.020), 0.40)
    )

    def basket(n, **kw):
        return hlx.products.nth_to_default_swap(
            TRADE, ["A", "B", "C"], n, "USD", "5Y", notional=POOL, coupon=0.01, correlation=0.3, **kw
        )

    # A first default is less likely under the t, the last likelier.
    assert basket(1, **T4).par_rate(m) < basket(1).par_rate(m)
    assert basket(3, **T4).par_rate(m) > basket(3).par_rate(m)
    # On the market's degrees of freedom, the same basket, with risk rows.
    marked = basket(1, copula_dof_key="CDX.NA.IG.46v1")
    m4 = m.with_copula_dof("CDX.NA.IG.46v1", 4.0, 4.0)
    assert marked.npv(m4) == basket(1, **T4).npv(m4)
    with pytest.raises(ValueError, match="not both"):
        basket(1, copula_dof_key="CDX.NA.IG.46v1", **T4)
    survival = hlx.credit.basket_survival_probability
    pds = [0.03, 0.05, 0.08]
    assert survival(pds, 0.3, 1, **T4) > survival(pds, 0.3, 1)
    assert survival(pds, 0.3, 3, **T4) < survival(pds, 0.3, 3)


def test_bad_degrees_of_freedom_are_value_errors():
    with pytest.raises(ValueError, match="degrees of freedom"):
        tranche(0.0, 0.03, factor_dof=2.0, idiosyncratic_dof=4.0)
    with pytest.raises(ValueError, match="both factor_dof and idiosyncratic_dof"):
        tranche(0.0, 0.03, factor_dof=4.0)
    with pytest.raises(ValueError, match="degrees of freedom"):
        hlx.credit.expected_tranche_loss(0.05, 0.6, 0.0, 0.03, 0.3, factor_dof=4.0, idiosyncratic_dof=1.0)
    with pytest.raises(ValueError, match="both factor_dof and idiosyncratic_dof"):
        hlx.credit.basket_survival_probability([0.05], 0.3, 1, idiosyncratic_dof=4.0)
