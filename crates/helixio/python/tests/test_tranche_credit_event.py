"""A tranche's credit event from Python.

`credit.after_credit_event` takes a CDO tranche as it
takes an index; the loss erodes the tranche from the bottom, the recovery
writes it down from the top, and the tranche lands on the surviving pool, as
Rust's `CdoTranche::after_credit_event` does. Hand arithmetic on one 1/125
name at 40% recovery of a 10,000,000 pool: 48,000 lost, 32,000 recovered.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime

import pytest

import helixio as hlx

from support import TRADE, credit_market

D = datetime.date
POOL = 10_000_000.0


def tranche(attach, detach, **kwargs):
    return hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=0.01, **kwargs
    )


def market():
    skew = hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)])
    return credit_market("CDX.NA.IG.46", 0.012).with_base_correlation("CDX.NA.IG.46v1", skew)


def test_the_equity_absorbs_the_loss_and_the_senior_is_written_down():
    after, settled = hlx.credit.after_credit_event(tranche(0.0, 0.03), "ACME", 1 / 125, 0.40, D(2026, 7, 10))
    assert isinstance(settled, hlx.credit.TrancheSettlement)
    assert after.product().code() == "CdoTranche"
    assert settled.entity() == "ACME" and settled.event_date() == D(2026, 7, 10)
    assert settled.protection() == pytest.approx(48_000.0, abs=1e-9)
    assert settled.write_down() == 0.0
    assert settled.accrued() == pytest.approx(-48_000.0 * 0.01 * 18 / 360, abs=1e-9)
    assert (settled.attach(), settled.detach()) == (0.0, pytest.approx((0.03 - 0.0048) / 0.992, abs=1e-15))
    _, senior = hlx.credit.after_credit_event(tranche(0.30, 1.0), "ACME", 1 / 125, 0.40, D(2026, 7, 10))
    assert senior.protection() == 0.0
    assert senior.write_down() == pytest.approx(32_000.0, abs=1e-8)
    assert senior.attach() == pytest.approx((0.30 - 0.0048) / 0.992, abs=1e-15)
    assert senior.detach() == pytest.approx(1.0, abs=1e-15)


def test_the_eroded_tranche_is_the_fresh_tranche_on_the_survivors():
    after, settled = hlx.credit.after_credit_event(tranche(0.03, 0.07), "ACME", 1 / 125, 0.40, D(2026, 7, 10))
    fresh = tranche(settled.attach(), settled.detach(), index_factor=0.992)
    m = market()
    assert after.npv(m) == fresh.npv(m)
    assert after.npv(m) != tranche(0.03, 0.07).npv(m)


def test_an_event_or_factor_the_tranche_cannot_carry_is_refused():
    with pytest.raises(ValueError, match="weight"):
        hlx.credit.after_credit_event(tranche(0.0, 0.03), "ACME", 1.5, 0.40, D(2026, 7, 10))
    with pytest.raises(ValueError, match="factor"):
        tranche(0.0, 0.03, index_factor=1.5)
    swap = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=POOL, coupon=0.01)
    with pytest.raises(ValueError, match="CdoTranche"):
        hlx.credit.after_credit_event(swap, "ACME", 1 / 125, 0.40, D(2026, 7, 10))
