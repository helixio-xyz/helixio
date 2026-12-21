"""The CDS a structured credit product pays its premium on.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
TRADE = D(2026, 5, 21)


def test_a_tranche_and_a_basket_hand_back_their_premium_contract():
    tranche = hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=1e8, attach=0.03, detach=0.07, coupon=0.05
    )
    contract = hlx.credit.premium_contract(tranche)
    assert repr(contract).startswith("Instrument(CreditDefaultSwap")
    premium = contract.legs()[0]
    assert len(premium) >= 20, "quarterly for five years"
    assert all(c.contract_rate() == pytest.approx(0.05) for c in premium.coupons())
    basket = hlx.products.nth_to_default_swap(
        TRADE, ["A", "B", "C"], 2, "USD", "5Y", notional=1e7, coupon=0.02, correlation=0.3
    )
    assert hlx.credit.premium_contract(basket).legs()[0].coupons()[0].contract_rate() == pytest.approx(0.02)


def test_anything_else_is_refused():
    swap = hlx.products.vanilla_swap("USD", D(2026, 1, 5), D(2029, 1, 5), fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    with pytest.raises(ValueError, match="premium_contract reads"):
        hlx.credit.premium_contract(swap)
