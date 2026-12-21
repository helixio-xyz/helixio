"""`Template.swap(trade_date)`: a swap draft with every term defaulted, refined
by verbs, struck by a stated rate or at par against a market.

The defaults, the two terminals, the refusals.
The draft is `products.ProductBuilder`, reads as a
draft, and values nothing. `with_termination` and
`with_maturity` are one verb.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
VAL = D(2026, 10, 1)
SOFR = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440, "30Y": 0.0450}


def market():
    return hlx.MarketContext(VAL).with_recipe_quotes("USD", {"USD-SOFR-OIS": SOFR})


def sofr():
    return hlx.templates.get("USD-SOFR-OIS")


def same_trade(a, b, m):
    """Two instruments are one trade when every cashflow row and the value agree
    to the bit; `Instrument` carries no `__eq__`, so this is how Python says it."""
    assert a.cashflow_records(m).to_dict() == b.cashflow_records(m).to_dict()
    assert a.npv(m) == b.npv(m)


def test_the_commonest_trade_is_one_line():
    m = market()
    swap = sofr().swap(VAL).at_par(m)
    assert isinstance(swap, hlx.Instrument)
    assert swap.product().code() == "OvernightIndexedSwap"
    assert abs(swap.npv(m)) < 1e-6
    dates = dict(swap.contract_dates())
    assert dates["effective"] == D(2026, 10, 5), "spot: Thursday 1 Oct plus two business days"
    assert dates["termination"] == D(2036, 10, 5)
    # Receiver on 10,000,000: raising the fixed rate makes the receiver richer.
    richer = sofr().swap(VAL).with_fixed_rate(swap.par_rate(m) + 0.001).build()
    assert richer.npv(m) > 0
    assert all(abs(c.notional() - 10_000_000) < 1e-9 for leg in swap.legs() for c in leg.coupons())
    # The rate it carries is the one-shot swap's par rate on the same dates.
    probe = sofr().vanilla_swap(VAL, "10Y", fixed_rate=0.0, notional=10_000_000, side="receiver")
    restated = sofr().vanilla_swap(VAL, "10Y", fixed_rate=probe.par_rate(m), notional=10_000_000, side="receiver")
    same_trade(swap, restated, m)


def test_a_refined_draft_equals_the_one_shot_swap():
    m = market()
    refined = (
        sofr().swap(VAL).with_maturity("2Y2Y").with_notional(100e6).with_side("payer").with_fixed_rate(0.048).build()
    )
    one_shot = sofr().vanilla_swap(VAL, "2Y2Y", fixed_rate=0.048, notional=100e6, side="payer")
    same_trade(refined, one_shot, m)


@pytest.mark.parametrize("end", [D(2031, 10, 5), "5Y", "2Y2Y"])
def test_termination_and_maturity_are_one_verb(end):
    a = sofr().swap(VAL).with_termination(end).with_fixed_rate(0.047).build()
    b = sofr().swap(VAL).with_maturity(end).with_fixed_rate(0.047).build()
    same_trade(a, b, market())
    if isinstance(end, datetime.date):
        assert dict(a.contract_dates())["termination"] == end


def test_a_draft_is_a_value():
    draft = sofr().swap(VAL)
    one = draft.with_notional(1.0).with_fixed_rate(0.04).build()
    two = draft.with_notional(2.0).with_fixed_rate(0.04).build()
    original = draft.with_fixed_rate(0.04).build()
    assert one.npv(market()) != two.npv(market())
    assert all(abs(c.notional() - 10_000_000) < 1e-9 for leg in original.legs() for c in leg.coupons())


def test_a_draft_without_a_rate_refuses_to_become_a_trade():
    with pytest.raises(ValueError) as refused:
        sofr().swap(VAL).build()
    text = str(refused.value)
    assert "with_fixed_rate" in text and "at_par" in text


def test_a_side_outside_the_vocabulary_is_refused():
    with pytest.raises(ValueError, match="payer") as refused:
        sofr().swap(VAL).with_side("long")
    assert "receiver" in str(refused.value)


@pytest.mark.parametrize("code", ["USD-SOFR-DEPO", "USD-SOFR-3M-FUT"])
def test_a_non_swap_template_refuses_to_draft(code):
    family = hlx.templates.get(code).family().label()
    with pytest.raises(ValueError) as refused:
        hlx.templates.get(code).swap(VAL)
    assert family in str(refused.value)


def test_a_draft_reads_as_a_draft_and_values_nothing():
    draft = sofr().swap(VAL)
    text = repr(draft)
    assert text.startswith("ProductBuilder(USD-SOFR-OIS")
    assert "2026-10-05" in text and "2036-10-05" in text
    assert "10,000,000" in text and "receiver" in text and "rate unset" in text
    assert "rate 0.047" in repr(draft.with_fixed_rate(0.047))
    assert not hasattr(draft, "npv") and not hasattr(draft, "par_rate")
    assert isinstance(draft, hlx.products.ProductBuilder)


@pytest.mark.parametrize(
    ("notional", "rendered"),
    [
        (12_345_678, "12,345,678"),
        (1_234_567.125, "1234567.125"),
        (10_000_000_000_000_000, "10000000000000000"),
    ],
)
def test_draft_repr_preserves_the_notional_before_a_rate_is_set(notional, rendered):
    draft = sofr().swap(VAL).with_notional(notional)
    assert repr(draft) == (
        f"ProductBuilder(USD-SOFR-OIS, 2026-10-05 → 2036-10-05, {rendered}, receiver, rate unset)"
    )
    priced = draft.with_fixed_rate(0.0).with_side("payer").with_csa("EUR")
    assert repr(priced) == (
        f"ProductBuilder(USD-SOFR-OIS, 2026-10-05 → 2036-10-05, {rendered}, payer, rate 0, under USD-CSA-EUR)"
    )


def test_at_par_follows_the_market():
    base = market()
    moved = base.under(hlx.Scenario("+25bp").shift("rate", 0.0025))
    at_base = sofr().swap(VAL).at_par(base)
    at_moved = sofr().swap(VAL).at_par(moved)
    assert at_base.npv(moved) != at_moved.npv(moved)
    assert abs(at_moved.npv(moved)) < 1e-6
    assert at_base.npv(moved) != 0.0


def test_a_side_is_one_vocabulary_on_every_constructor_that_takes_one():
    Side = hlx.products.Side
    template = sofr()
    payer = template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, side="payer")
    typed = template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, side=Side.Payer)
    default = template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, side="receiver")
    receiver = template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, side=Side.Receiver)
    drafted = template.swap(VAL).with_maturity("5Y").with_notional(1e6).with_fixed_rate(0.04).with_side("payer").build()
    def sides(swap):
        return [str(leg.direction()) for leg in swap.legs()]

    assert sides(payer) == sides(typed) == sides(drafted)
    assert sides(default) == sides(receiver) != sides(payer)
    with pytest.raises(ValueError, match="expected one of: payer, receiver"):
        template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, side="pay")
    with pytest.raises(TypeError, match="pays_fixed"):
        template.vanilla_swap(VAL, "5Y", fixed_rate=0.04, notional=1e6, pays_fixed=True, side="receiver")


def test_a_draft_with_no_rate_is_refused_in_the_words_a_caller_types():
    """The refusal names the two verbs that fix it, each as it is spelled in
    both languages, and no other spelling of either."""
    with pytest.raises(ValueError) as refused:
        sofr().swap(VAL).build()
    message = str(refused.value)
    assert message == (
        "the swap has no fixed rate: state one with `with_fixed_rate`, or "
        "strike it at par against a market with `at_par`"
    )
    for verb in ("with_fixed_rate", "at_par"):
        assert hasattr(hlx.products.ProductBuilder, verb)


def test_a_fra_and_a_zero_coupon_swap_state_their_side():
    """The Rust builders default a FRA and a zero-coupon swap to the payer and
    a swap to the receiver. Python keeps the one default a swap has and asks
    the other two to say which, so no trade inherits the opposite of what a
    caller assumed."""
    fras = hlx.templates.get("EUR-EURIBOR-3M-FRA")
    zcs = hlx.templates.get("EUR-EURIBOR-3M-ZCS")
    with pytest.raises(TypeError, match="missing 1 required keyword argument: 'side'"):
        fras.forward_rate_agreement(VAL, "3M", notional=1e6, struck_rate=0.03)
    with pytest.raises(TypeError, match="missing 1 required keyword argument: 'side'"):
        zcs.zero_coupon_swap(VAL, "5Y", notional=1e6, fixed_rate=0.03)
    payer = fras.forward_rate_agreement(VAL, "3M", notional=1e6, struck_rate=0.03, side="payer")
    receiver = fras.forward_rate_agreement(VAL, "3M", notional=1e6, struck_rate=0.03, side=hlx.products.Side.Receiver)
    assert payer.product() == receiver.product() == hlx.products.ProductKind.ForwardRateAgreement
