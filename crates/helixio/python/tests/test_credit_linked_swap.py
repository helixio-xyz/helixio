"""A credit-linked swap from Python.

Legs tagged `independent`, `contingent`, `default` or
`recovery` against one entity, in one currency or several. The role strings
are a closed vocabulary; `accrual_on_default` names how accrual to the
default settles; the five diagnostics sum to the value; a swap with legs in
two currencies is the two single-currency swaps at spot; the declaration
names the entity's curve in every leg currency and every discount key.
"""

import datetime

import pytest

import helixio as hlx

from support import TRADE, credit_market, flat_curve

D = datetime.date
NOTIONAL = 1_000_000.0
DATES = [TRADE, D(2027, 5, 21), D(2028, 5, 22), D(2029, 5, 21), D(2030, 5, 21), D(2031, 5, 21)]
SCHEDULE = hlx.dates.Schedule.from_dates(DATES)
ENDS = DATES[1:]
SPOT = 1.10
ACME_EUR = "ACME/SeniorUnSec/XR14/EUR"


def market() -> hlx.MarketContext:
    pillars = [D(2032, 6, 20), D(2037, 6, 20)]
    return (
        credit_market("ACME", 0.02)
        .with_discount("EUR", flat_curve(TRADE, 0.02, pillars))
        .with_credit_curve(ACME_EUR, hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.018), 0.35)
        .with_fx_rates([("EUR", "USD", SPOT)])
    )


def fixed(currency: str, rate: float, direction: str = "receive") -> hlx.Leg:
    strip = hlx.legs.fixed_rate_coupons(SCHEDULE, ENDS, currency, notional=NOTIONAL, fixed_rate=rate, day_count="ACT/360")
    return hlx.Leg(strip, direction, currency)


def face(currency: str, direction: str = "receive") -> hlx.Leg:
    return hlx.Leg([hlx.legs.redemption(currency, d, amount=NOTIONAL) for d in ENDS], direction, currency)


def funded(**kwargs) -> hlx.Instrument:
    return hlx.products.credit_linked_swap(
        "ACME", "USD", [(fixed("USD", 0.05), "contingent"), (face("USD"), "recovery")], **kwargs
    )


def test_a_swap_books_and_its_parts_sum_to_its_value():
    m = market()
    swap = funded()
    assert swap.product().code() == "CreditLinkedSwap"
    parts = swap.diagnostics(m)
    total = (
        parts.independent
        + parts.contingent
        + parts.contingent_accrual
        + parts.default_payments
        + parts.recovery_payments
    )
    assert total == pytest.approx(parts.npv(), rel=1e-15)
    assert parts.npv() == swap.npv(m)
    assert parts.contingent > 0.0 and parts.recovery_payments > 0.0
    assert parts.contingent_accrual > 0.0, "accrual settles halfway by default"
    assert parts.independent == 0.0 and parts.default_payments == 0.0
    assert len(swap.legs()) == 2
    assert ("market_recovery", "true") in swap.market_data_needs()


def test_the_roles_are_a_closed_vocabulary():
    with pytest.raises(ValueError, match="independent"):
        hlx.products.credit_linked_swap("ACME", "USD", [(fixed("USD", 0.05), "optional")])
    member = hlx.products.credit_linked_swap("ACME", "USD", [(fixed("USD", 0.05), hlx.credit.LegRole.Contingent)])
    spelled = hlx.products.credit_linked_swap("ACME", "USD", [(fixed("USD", 0.05), "Contingent")])
    m = market()
    assert member.npv(m) == spelled.npv(m)
    assert str(hlx.credit.LegRole.Recovery) == "recovery"
    assert hlx.credit.DefaultPaymentTime.AtMaturity.code() == "at_maturity"


def test_accrual_is_settled_one_way_or_the_other():
    m = market()
    with pytest.raises(TypeError, match="settles_accrual"):
        funded(settles_accrual=True)
    none = funded(accrual_on_default="none").diagnostics(m)
    assert none.contingent_accrual == 0.0
    halfway = funded(accrual_on_default="halfway").diagnostics(m)
    default = funded().diagnostics(m)
    assert halfway.contingent_accrual == default.contingent_accrual > 0.0
    proportional = funded(accrual_on_default=hlx.credit.AccrualOnDefault.Proportional).diagnostics(m)
    assert proportional.contingent_accrual == pytest.approx(halfway.contingent_accrual, rel=0.05)


def test_a_fixed_recovery_holds_the_market_recovery_still():
    m = market()
    default_leg = [(face("USD"), "default")]
    on_market = hlx.products.credit_linked_swap("ACME", "USD", default_leg)
    fixed_at = hlx.products.credit_linked_swap("ACME", "USD", default_leg, fixed_recovery=0.40)
    assert on_market.npv(m) == fixed_at.npv(m)
    assert ("market_recovery", "true") not in fixed_at.market_data_needs()
    with pytest.raises(ValueError, match=r"\[0, 1\]"):
        hlx.products.credit_linked_swap("ACME", "USD", default_leg, fixed_recovery=1.5)


def test_paying_later_is_worth_less():
    m = market()
    values = [
        hlx.products.credit_linked_swap("ACME", "USD", [(face("USD"), "default")], default_payment_time=when).npv(m)
        for when in ("at_default", "at_period_end", hlx.credit.DefaultPaymentTime.AtMaturity)
    ]
    assert values[0] > values[1] > values[2]


def test_two_currencies_are_two_swaps_at_spot():
    m = market()
    usd_legs = [(fixed("USD", 0.05), "contingent")]
    eur_legs = [(face("EUR", "pay"), "default"), (fixed("EUR", 0.02), "independent")]
    both = hlx.products.credit_linked_swap("ACME", "USD", usd_legs + eur_legs, fixed_recovery=0.40)
    usd_only = hlx.products.credit_linked_swap("ACME", "USD", usd_legs, fixed_recovery=0.40)
    eur_only = hlx.products.credit_linked_swap("ACME", "EUR", eur_legs, fixed_recovery=0.40)
    # The quote settles at spot: the euro value converts at today's rate.
    today = m.fx_rate_today("EUR", "USD")
    assert both.npv(m) == pytest.approx(usd_only.npv(m) + eur_only.npv(m) * today, rel=1e-12)
    needs = both.market_data_needs()
    assert ("credit_entity", "ACME/SeniorUnSec/XR14/USD") in needs
    assert ("credit_basket", ACME_EUR) in needs
    assert ("foreign_discount_basket", "EUR") in needs
    assert ("discount", "USD") in needs
    # The entity's EUR curve is what the EUR legs read: without it, no value.
    without = credit_market("ACME", 0.02).with_discount("EUR", flat_curve(TRADE, 0.02, [D(2037, 6, 20)])).with_fx_rates(
        [("EUR", "USD", SPOT)]
    )
    with pytest.raises(Exception, match="EUR"):
        both.npv(without)


def test_a_mismatched_product_is_refused_by_the_reading():
    swap = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(TRADE, "5Y", fixed_rate=0.03, notional=NOTIONAL, side="receiver")
    with pytest.raises(ValueError, match="diagnostics takes .* not a OvernightIndexedSwap"):
        swap.diagnostics(market())
    with pytest.raises(ValueError, match="at least one leg"):
        hlx.products.credit_linked_swap("ACME", "USD", [])
