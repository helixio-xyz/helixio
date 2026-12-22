"""One credit curve, one spelling: a product accepts the market's own
`ENTITY/SENIORITY/DOCCLAUSE/CCY` key, and a CDS without a market recovery
says that is what is missing."""

import pytest

import helixio as hlx

from support import NOTIONAL, TRADE, credit_market


def cds(reference: str, currency: str = "USD") -> hlx.Instrument:
    return hlx.products.credit_default_swap(TRADE, reference, currency, "5Y", notional=NOTIONAL, coupon=0.01)


def test_the_markets_key_names_the_same_contract():
    market = credit_market("ACME", 0.015)
    assert cds("ACME/SeniorUnSec/XR14/USD").npv(market) == cds("ACME").npv(market)


def test_a_key_in_another_currency_is_refused():
    with pytest.raises(ValueError, match="quoted in EUR"):
        cds("ACME/SeniorUnSec/XR14/EUR")


def test_a_missing_recovery_is_named():
    market = credit_market("ACME", 0.015, recovery=None)
    with pytest.raises(hlx.MissingMarketInputError, match="with_credit_curve") as caught:
        cds("ACME").npv(market)
    assert (caught.value.kind, caught.value.key) == ("recovery", "ACME/SeniorUnSec/XR14/USD")
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        cds("ACME").cashflow_records(market)
    assert caught.value.kind == "recovery"


def test_a_book_names_the_trade_whose_recovery_is_missing():
    market = credit_market("ACME", 0.015, recovery=None)
    with pytest.raises(hlx.MissingMarketInputError, match="CDS-1") as caught:
        hlx.Book([("CDS-1", cds("ACME"), 1.0)], market=market).npv()
    assert (caught.value.kind, caught.value.trade) == ("recovery", "CDS-1")
