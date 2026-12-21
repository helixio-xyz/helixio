"""The credit kernels as free functions.

The ISDA interval kernels and the one-factor copula kernels, checked against
the identities their formulas state rather than against a pinned figure.
"""

import math

import pytest

import helixio as hlx


def test_the_expected_tranche_loss_reconciles_to_the_pool_loss():
    pd, lgd, rho = 0.05, 0.6, 0.3
    pool = pd * lgd
    # A full capital structure carries the whole expected pool loss.
    ladder = [0.0, 0.03, 0.07, 0.15, 1.0]
    total = sum(hlx.credit.expected_tranche_loss(pd, lgd, a, d, rho) for a, d in zip(ladder, ladder[1:]))
    assert total == pytest.approx(pool, rel=1e-6)
    # At zero correlation the pool loss is deterministic, so a tranche's loss
    # is its clamp.
    for a, d in zip(ladder, ladder[1:]):
        assert hlx.credit.expected_tranche_loss(pd, lgd, a, d, 0.0) == pytest.approx(
            min(max(pool - a, 0.0), d - a), abs=1e-9
        )
    assert hlx.credit.expected_tranche_loss(0.0, lgd, 0.0, 0.03, rho) == 0.0
    with pytest.raises(ValueError, match="attach"):
        hlx.credit.expected_tranche_loss(pd, lgd, 0.5, 0.2, rho)
    with pytest.raises(ValueError, match="correlation"):
        hlx.credit.expected_tranche_loss(pd, lgd, 0.0, 0.03, 1.0)


def test_the_basket_survival_is_the_independent_product_at_zero_correlation():
    pds = [0.02, 0.05, 0.10]
    first = hlx.credit.basket_survival_probability(pds, 0.0, 1)
    assert first == pytest.approx(math.prod(1.0 - p for p in pds), rel=1e-9)
    last = hlx.credit.basket_survival_probability(pds, 0.0, 3)
    assert last == pytest.approx(1.0 - math.prod(pds), rel=1e-9)
    # Correlation raises the chance that nobody defaults and lowers the
    # chance that everybody does.
    assert hlx.credit.basket_survival_probability(pds, 0.5, 1) > first
    assert hlx.credit.basket_survival_probability(pds, 0.5, 3) < last
    with pytest.raises(ValueError, match="rank"):
        hlx.credit.basket_survival_probability(pds, 0.3, 4)
    with pytest.raises(ValueError, match="correlation"):
        hlx.credit.basket_survival_probability(pds, -0.1, 1)
