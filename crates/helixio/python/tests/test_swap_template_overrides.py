"""A registered single-currency swap template restated per leg: the trade
differs from the market convention and is still built from the template."""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 1, 2)


@pytest.fixture(scope="module")
def market() -> hlx.MarketContext:
    flat = hlx.curves.DiscountCurve.flat(VAL, 0.025)
    return (
        hlx.MarketContext(VAL)
        .with_discount("EUR", flat)
        .with_projection("EUR-EURIBOR-3M", flat)
        .with_projection("EUR-EURIBOR-6M", flat)
        .with_projection("EUR-ESTR", flat)
    )


def zcs(template):
    return template.zero_coupon_swap(VAL, "5Y", notional=1e6, fixed_rate=0.03, side="payer")


def test_a_zcs_fixed_leg_accrues_simply_when_asked(market):
    registered = hlx.templates.get("EUR-EURIBOR-3M-ZCS")
    simple = registered.with_leg_conventions("fixed", accrual_compounding="Simple")
    # 1 + K·τ pays less than (1 + K)^τ over five years, so the payer is worth more.
    assert zcs(simple).npv(market) > zcs(registered).npv(market)
    assert zcs(registered).npv(market) == zcs(hlx.templates.get("EUR-EURIBOR-3M-ZCS")).npv(market)


def test_a_vanilla_float_leg_resets_on_the_stated_frequency(market):
    registered = hlx.templates.get("EUR-EURIBOR-6M-IRS")
    quarterly = registered.with_leg_conventions("float", frequency="Quarterly")

    def floats(t):
        rows = t.vanilla_swap(VAL, "2Y", fixed_rate=0.03, notional=1e6, side="receiver").cashflow_records(market)
        return sum(1 for k in rows["kind"] if k == "Ibor")

    assert floats(quarterly) == 2 * floats(registered)


def test_a_term_the_leg_does_not_carry_is_refused_by_name():
    ois = hlx.templates.get("EUR-ESTR-OIS")
    with pytest.raises(ValueError, match="frequency"):
        ois.with_leg_conventions("float", frequency="Quarterly")
    with pytest.raises(ValueError, match="calendar|date_generation"):
        ois.with_leg_conventions("fixed", date_generation="Backward")
    with pytest.raises(ValueError, match="leg"):
        ois.with_leg_conventions("leg1", frequency="Annual")
