"""A tranche's stochastic recovery from Python.

`products.cdo_tranche(recovery_floor=)` is Rust's
`CdoTranche::with_recovery_floor` — Amraoui-Hitier recovery falling with the
common factor towards the floor, each name's expected loss staying its CDS's.
At 40% mean recovery a 60-100% super senior carries loss only under a floor.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import pytest

import helixio as hlx

from support import TRADE, credit_market

POOL = 10_000_000.0


def tranche(attach, detach, **kwargs):
    return hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=0.01, **kwargs
    )


def market():
    skew = hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)])
    return credit_market("CDX.NA.IG.46", 0.012).with_base_correlation("CDX.NA.IG.46v1", skew)


def test_the_floor_moves_loss_up_the_structure():
    m = market()
    assert tranche(0.60, 1.0).par_rate(m) == 0.0
    assert tranche(0.60, 1.0, recovery_floor=0.1).par_rate(m) > 1e-6
    assert tranche(0.0, 0.03, recovery_floor=0.1).par_rate(m) < tranche(0.0, 0.03).par_rate(m)
    # The whole structure keeps the index's expected loss.
    assert tranche(0.0, 1.0, recovery_floor=0.1).npv(m) == pytest.approx(tranche(0.0, 1.0).npv(m), rel=1e-9)
    # A floor at the mean is constant recovery.
    at_mean = tranche(0.03, 0.07, recovery_floor=0.40).npv(m)
    assert at_mean == pytest.approx(tranche(0.03, 0.07).npv(m), rel=1e-12)


def test_a_floor_the_pool_cannot_carry_is_refused():
    with pytest.raises(ValueError, match="recovery floor"):
        tranche(0.0, 0.03, recovery_floor=1.0)
    with pytest.raises(hlx.HelixError, match="recovery floor above the mean"):
        tranche(0.0, 0.03, recovery_floor=0.45).npv(market())
