"""Index CDS intrinsic value from Python.

A pool whose names all carry the index curve reproduces
the index's value and par spread.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import pytest

import helixio as hlx

from support import TRADE, credit_id, flat_curve
import datetime


def market():
    discount = flat_curve(TRADE, 0.03, [datetime.date(2032, 6, 20), datetime.date(2037, 6, 20)])
    m = hlx.MarketContext(TRADE).with_discount("USD", discount)
    for name in ["CDX.NA.IG.46", "A", "B"]:
        m = m.with_credit_curve(credit_id(name), hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40)
    return m


def test_a_homogeneous_pool_is_the_index():
    index = hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 46, "5Y", notional=10_000_000.0, side="buyer")
    m = market()
    intrinsic_read = hlx.credit.index_intrinsic(index, [("A", 0.5), ("B", 0.5)], m)
    value, spread = intrinsic_read.npv, intrinsic_read.spread
    assert value == pytest.approx(index.npv(m), rel=1e-10)
    assert spread == pytest.approx(index.par_rate(m), rel=1e-12)
