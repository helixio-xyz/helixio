"""Correlation and recovery risk from Python.

Base correlation and market recovery carry rows in the
risk vector — one per quoted correlation point, one per entity's recovery —
and a book also reports finite bumps of them keyed by credit index and by
entity, whose first order is those rows.
"""

import pytest

import helixio as hlx

from support import TRADE, credit_market, on, risk_pair


def cds(entity):
    return hlx.products.credit_default_swap(
        TRADE, entity, "USD", "5Y", notional=10_000_000.0, coupon=0.01, side="buyer"
    )


def test_a_protection_buyer_loses_when_recovery_rises():
    m = credit_market("ACME", 0.02, 0.40)
    book = hlx.Book().add("CDS", cds("ACME"), 1.0)
    rows = dict(on(book, m).credit_bumps("recovery").to_rows())
    assert rows["ACME/SeniorUnSec/XR14/USD"] < 0.0
    # Linear in the bump: twice the bump, twice the move.
    twice = dict(on(book, m).credit_bumps("recovery", 0.02).to_rows())
    assert twice["ACME/SeniorUnSec/XR14/USD"] == pytest.approx(2 * rows["ACME/SeniorUnSec/XR14/USD"], rel=1e-9)


def test_no_correlation_curve_no_rows_and_a_bad_bump_is_refused():
    m = credit_market("ACME", 0.02, 0.40)
    book = hlx.Book().add("CDS", cds("ACME"), 1.0)
    assert on(book, m).credit_bumps("correlation").to_rows() == []
    with pytest.raises(hlx.RiskError, match="ACME"):
        on(book, m).credit_bumps("recovery", 0.7).to_rows()


def test_the_recovery_row_is_the_bump_analytics_first_order():
    """The entity's AD recovery row and the recovery bump over its size agree
    to the bump's second order: the protection leg is linear in `1 - R` with
    the curve held, so they agree to rounding."""
    m = credit_market("ACME", 0.02, 0.40)
    book = hlx.Book().add("CDS", cds("ACME"), 1.0)
    _, risk = risk_pair(book, m)
    rows = dict(zip(risk["input"], risk["value"]))
    h = 1e-4
    bumped = dict(on(book, m).credit_bumps("recovery", h).to_rows())["ACME/SeniorUnSec/XR14/USD"]
    assert rows["recovery ACME/SeniorUnSec/XR14/USD"] == pytest.approx(bumped / h, rel=1e-6)
