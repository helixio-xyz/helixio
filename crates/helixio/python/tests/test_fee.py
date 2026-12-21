"""`products.fee`: one known amount on a date, discounted, and tabled as one
row worth its value."""

import datetime

import pytest

import helixio as hlx

D = datetime.date
REF = D(2025, 6, 2)


def market() -> hlx.MarketContext:
    curve = hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.72)], "loglinear")
    return hlx.MarketContext(REF).with_discount("EUR", curve)


def test_a_fee_is_its_discounted_amount():
    m = market()
    paid = hlx.products.fee("EUR", D(2025, 9, 15), amount=-1.5e6)
    df = m.discount_factor("EUR", D(2025, 9, 15))
    assert paid.npv(m) == pytest.approx(-1.5e6 * df, rel=1e-14)
    assert paid.product().code() == "Fee"
    rows = paid.cashflow_records(m).to_dict()
    assert rows["kind"] == ["Fee"] and rows["direction"] == ["pay"]
    assert rows["pv"] == [pytest.approx(paid.npv(m), rel=1e-14)]
    assert hlx.products.fee("EUR", D(2025, 5, 30), amount=1e6).npv(m) == 0.0
    with pytest.raises(ValueError):
        hlx.products.fee("EUR", D(2025, 9, 15), amount=float("nan"))


def test_a_fee_received_is_tabled_on_the_receive_side():
    m = market()
    received = hlx.products.fee("EUR", D(2025, 9, 15), amount=1.5e6)
    paid = hlx.products.fee("EUR", D(2025, 9, 15), amount=-1.5e6)
    assert received.npv(m) == -paid.npv(m) > 0.0
    rows = received.cashflow_records(m).to_dict()
    assert rows["direction"] == ["receive"] and rows["amount"] == [1.5e6]


def test_a_fee_paying_on_the_valuation_date_has_settled():
    m = market()
    today = hlx.products.fee("EUR", REF, amount=1e6)
    assert today.npv(m) == 0.0
    assert today.cashflow_records(m).to_dict()["kind"] == []
    tomorrow = hlx.products.fee("EUR", D(2025, 6, 3), amount=1e6)
    assert 0.0 < tomorrow.npv(m) < 1e6
    assert tomorrow.cashflow_records(m).to_dict()["kind"] == ["Fee"]


def test_a_fee_s_only_risk_is_its_discount_curve():
    m = market()
    book = hlx.Book().add("FEE", hlx.products.fee("EUR", D(2030, 6, 3), amount=-1.5e6), 1.0)
    book.attach_market(m)
    bumped = book.under(hlx.Scenario("+1bp").shift("discount(EUR)", 0.0001)).npv() - book.npv()
    by_hand = 1.5e6 * m.discount_factor("EUR", D(2030, 6, 3)) * (D(2030, 6, 3) - REF).days / 365.0 * 0.0001
    assert bumped == pytest.approx(by_hand, rel=1e-3)


def csa_market() -> hlx.MarketContext:
    """USD cash and USD under a EUR CSA on visibly different curves."""
    cash = hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.65)], "loglinear")
    under_eur = hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.70)], "loglinear")
    return hlx.MarketContext(REF).with_discount("USD", cash).with_discount("USD", under_eur, collateral="EUR")


def test_a_fee_under_a_csa_discounts_on_the_csa_s_curve():
    m = csa_market()
    pays = D(2030, 6, 3)
    cash = hlx.products.fee("USD", pays, amount=1e6)
    assert cash.npv(m) == pytest.approx(1e6 * m.discount_factor("USD", pays), rel=1e-14)

    acme = hlx.Counterparty("ACME", "EUR-ESTR")
    under_csa = 1e6 * m.discount_factor("USD", pays, collateral="EUR")
    assert under_csa != pytest.approx(cash.npv(m), rel=1e-3)
    for stated in ({"csa": "EUR"}, {"csa": "EUR-ESTR"}, {"counterparty": acme}):
        fee = hlx.products.fee("USD", pays, amount=1e6, **stated)
        assert fee.npv(m) == pytest.approx(under_csa, rel=1e-14), stated
        assert fee.cashflow_records(m).to_dict()["pv"] == [pytest.approx(under_csa, rel=1e-14)]

    # A CSA in the fee's own currency is its cash collateral.
    assert hlx.products.fee("USD", pays, amount=1e6, csa="USD").npv(m) == cash.npv(m)


def test_a_fee_states_its_csa_once_and_refuses_one_that_is_none():
    acme = hlx.Counterparty("ACME", "EUR-ESTR")
    with pytest.raises(ValueError, match="once"):
        hlx.products.fee("USD", D(2030, 6, 3), amount=1e6, csa="EUR", counterparty=acme)
    with pytest.raises(ValueError):
        hlx.products.fee("USD", D(2030, 6, 3), amount=1e6, csa="not a csa")
