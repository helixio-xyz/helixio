"""An index credit event from Python.

`credit.after_credit_event` re-versions the index
and says what the event settles, as Rust's `after_credit_event` does.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
TRADE = D(2026, 5, 21)


def index(buys=True):
    return hlx.products.index_credit_default_swap(
        "CDX.NA.IG", TRADE, 46, "5Y", notional=10_000_000.0, side="buyer" if buys else "seller"
    )


def test_one_name_of_125_settles_its_protection_and_accrual():
    after, settled = hlx.credit.after_credit_event(index(), "ACME", 1 / 125, 0.40, D(2026, 7, 10))
    assert after.product().code() == "IndexCreditDefaultSwap"
    assert settled.entity() == "ACME" and settled.event_date() == D(2026, 7, 10)
    assert settled.protection() == pytest.approx(48_000.0, abs=1e-9)
    assert settled.accrued() == pytest.approx(-80_000.0 * 0.01 * 18 / 360, abs=1e-9)


def test_an_event_the_index_cannot_carry_is_refused():
    with pytest.raises(ValueError, match="weight"):
        hlx.credit.after_credit_event(index(), "ACME", 1.5, 0.40, D(2026, 7, 10))
    with pytest.raises(ValueError, match="recovery"):
        hlx.credit.after_credit_event(index(), "ACME", 1 / 125, 1.2, D(2026, 7, 10))
