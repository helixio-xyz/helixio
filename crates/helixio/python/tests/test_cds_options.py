"""Single-name CDS options from Python.

Black on the forward spread over the forward risky annuity;
payer less receiver is the forward less the strike on the annuity.
"""

import datetime

import pytest

import helixio as hlx

from support import credit_market

D = datetime.date


def test_payer_receiver_parity():
    m = credit_market("ACME", 0.02, 0.40)
    expiry = D(2026, 11, 20)
    underlying = hlx.products.credit_default_swap(expiry, "ACME", "USD", "5Y", notional=10_000_000.0, coupon=0.01, side="buyer")
    terms = {"strike": 0.011, "vol": 0.45, "market": m}
    option = hlx.credit.cds_option_value(underlying, expiry, side="payer", **terms)
    payer, forward, annuity = option.npv, option.forward, option.annuity
    receiver = hlx.credit.cds_option_value(
        underlying, expiry, side=hlx.products.Side.Receiver, **terms
    ).npv
    assert payer - receiver == pytest.approx(annuity * (forward - 0.011), rel=1e-9)
    # The seller of a payer holds its negation; an option's words are refused.
    short = hlx.credit.cds_option_value(underlying, expiry, side="payer", position="short", **terms).npv
    assert short == -payer
    with pytest.raises(ValueError, match="unknown side"):
        hlx.credit.cds_option_value(underlying, expiry, side="call", **terms)


@pytest.mark.parametrize("side", ["payer", "receiver"])
def test_knockout_implied_vol_from_currency_premium(side):
    m = credit_market("ACME", 0.02, 0.40)
    expiry = D(2026, 11, 20)
    trade = hlx.products.credit_default_swap(expiry, "ACME", "USD", "5Y", notional=1_000_000, coupon=0.01)
    terms = dict(strike=0.012, side=side, market=m)
    premium = hlx.credit.cds_option_value(trade, expiry, vol=0.45, **terms).npv
    iv = hlx.credit.cds_option_implied_vol(trade, expiry, premium=premium, **terms)
    assert iv == pytest.approx(0.45, abs=1e-8)
    with pytest.raises(hlx.PricingError, match="invalid CDS option premium"):
        hlx.credit.cds_option_implied_vol(trade, expiry, premium=-1.0, **terms)


@pytest.mark.parametrize("buy", [True, False])
def test_default_at_step_in(buy):
    m = credit_market("ACME", 0.02, 0.40)
    swap = hlx.products.credit_default_swap(
        D(2026, 5, 21), "ACME", "USD", "5Y", notional=1_000_000, coupon=0.01, side="buyer" if buy else "seller"
    )
    jump = hlx.credit.cds_jump_to_default(swap, m)
    assert jump + swap.npv(m) == pytest.approx(600_000 if buy else -600_000)
