"""`products.money_market` booked as a loan: drawdown, interest and repayment,
as two legs, each row checked against the contract it states."""

import datetime

import pytest

import helixio as hlx

D = datetime.date
REF = D(2025, 6, 2)


def market() -> hlx.MarketContext:
    curve = hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.68)], "loglinear")
    return hlx.MarketContext(REF).with_discount("USD", curve)


def test_a_money_market_amortises_in_a_straight_line():
    """`amortisation="Straight-Line"`: equal repayments, each period's interest
    on what is still outstanding."""
    m = market()
    dates = [D(2025 + i, 6, 4) for i in range(6)]
    sch = hlx.dates.Schedule.from_dates(dates)
    loan = hlx.products.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, day_count="30/360", amortisation="Straight-Line")
    rows = loan.cashflow_records(m).to_dict()
    fixed = [i for i, k in enumerate(rows["kind"]) if k == "Fixed"]
    assert [rows["notional"][i] for i in fixed] == [1e6, 8e5, 6e5, 4e5, 2e5]
    repaid = [rows["amount"][i] for i, k in enumerate(rows["kind"]) if k == "Redemption"][1:]
    assert repaid == pytest.approx([2e5] * 5, rel=1e-15)
    folded = hlx.products.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, day_count="30/360", amortisation="straight_line")
    assert folded.npv(m) == loan.npv(m)
    with pytest.raises(ValueError, match="straight_line"):
        hlx.products.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, day_count="30/360", amortisation="balloon")


ACME = "ACME/SeniorUnSec/XR14/USD"


def credit_market(hazard: float, recovery: float | None = 0.4) -> hlx.MarketContext:
    return market().with_credit_curve(ACME, hlx.curves.SurvivalCurve.flat_hazard(REF, hazard), recovery)


def test_a_credit_linked_money_market_is_worth_less_to_its_lender():
    dates = [D(2025 + i, 6, 2) for i in range(6)]
    sch = hlx.dates.Schedule.from_dates(dates)

    def loan(direction):
        return hlx.products.money_market(
            sch, "USD", kind="loan", direction=direction, notional=1e6, rate=0.05, day_count="30/360")

    linked = hlx.products.credit_linked_money_market(loan("lend"), ACME)
    assert linked.product().code() == "CreditLinkedMoneyMarket"
    riskless = loan("lend").npv(credit_market(0.02))
    tagged = linked.npv(credit_market(0.02))
    assert tagged < riskless
    assert linked.npv(credit_market(0.0)) == pytest.approx(riskless, rel=1e-12)
    borrower = hlx.products.credit_linked_money_market(loan("borrow"), ACME)
    assert borrower.npv(credit_market(0.02)) == pytest.approx(-tagged, rel=1e-12)
    with pytest.raises(hlx.MissingMarketInputError, match="market recovery"):
        linked.npv(credit_market(0.02, None))


def test_a_credit_linked_deposit_is_worth_less_than_the_riskless_one():
    start, end = D(2025, 8, 1), D(2026, 2, 2)
    t = hlx.templates.get("USD-SOFR-DEPO")
    riskless = t.money_market(start, end, kind="deposit", direction="lend", rate=0.04, notional=1e6)
    tagged = hlx.products.credit_linked_money_market(riskless, ACME)
    assert tagged.npv(credit_market(0.02)) < riskless.npv(credit_market(0.02))
    on_index = hlx.templates.get("EUR-EURIBOR-6M-IRS").money_market(
        start, end, kind="deposit", direction="lend", rate=0.04, notional=1e6)
    with pytest.raises(ValueError, match="carries no credit"):
        hlx.products.credit_linked_money_market(on_index, "ACME/SeniorUnSec/XR14/EUR")


def test_a_money_market_floats_on_an_overnight_index():
    m = market().with_projection("USD-SOFR", hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.68)], "loglinear"))
    sch = hlx.dates.Schedule.from_dates([D(2025, 6, 4), D(2025, 9, 4), D(2025, 12, 4)])
    floater = hlx.products.money_market(sch, "USD", kind="loan", direction="lend", notional=1e6, index="USD-SOFR", spread=0.01, day_count="ACT/360")
    flat = hlx.products.money_market(sch, "USD", kind="loan", direction="lend", notional=1e6, index="USD-SOFR", day_count="ACT/360")
    rows = floater.cashflow_records(m).to_dict()
    assert sum(rows["pv"]) == pytest.approx(floater.npv(m), rel=1e-12)
    assert floater.npv(m) > flat.npv(m)
    with pytest.raises(ValueError, match="exactly one of rate and index"):
        hlx.products.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, index="USD-SOFR", day_count="ACT/360")
    with pytest.raises(ValueError, match="exactly one of rate and index"):
        hlx.products.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, day_count="ACT/360")


def test_a_puttable_money_market_from_the_lenders_side():
    """A multi-period deposit the depositor may withdraw at par each year:
    a lender's loan with puts, worth at least the plain deposit."""
    m = market().with_hull_white("USD", 0.03, 0.01)
    sch = hlx.dates.Schedule.from_dates([D(2025 + i, 6, 4) for i in range(5)])
    deposit = hlx.products.money_market(sch, "USD", kind="loan", direction="lend", notional=1e6, rate=0.03, day_count="ACT/360")
    puttable = hlx.products.callable_money_market(
        deposit, [{"date": D(2026 + i, 6, 4), "price": 100.0, "kind": "put"} for i in range(3)])
    assert puttable.npv(m) >= deposit.npv(m)
    floater = hlx.products.money_market(sch, "USD", kind="loan", direction="lend", notional=1e6, index="USD-SOFR", spread=0.01, day_count="ACT/360")
    with pytest.raises(ValueError, match="inside a period"):
        hlx.products.callable_money_market(floater, [{"date": D(2026, 9, 4), "price": 100.0, "kind": "call"}])
    prepayable = hlx.products.callable_money_market(floater, [{"date": D(2026, 6, 4), "price": 100.0, "kind": "call"}])
    sofr = m.with_projection(
        "USD-SOFR", hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.68)], "loglinear"))
    assert prepayable.npv(sofr) < floater.npv(sofr)
    with pytest.raises(hlx.PricingError, match="not yet drawn"):
        hlx.bonds.clean_price_at_oas(puttable, m, 0.0)
    drawn = hlx.products.callable_money_market(
        hlx.products.money_market(hlx.dates.Schedule.from_dates([D(2025 + i, 6, 2) for i in range(5)]), "USD", kind="loan", direction="lend", notional=1e6, rate=0.03, day_count="ACT/360"),
        [{"date": D(2026 + i, 6, 2), "price": 100.0, "kind": "put"} for i in range(3)])
    clean = hlx.bonds.clean_price_at_oas(drawn, m, 0.0)
    assert clean == pytest.approx(drawn.npv(m) / 1e4, rel=1e-12)
    spread = hlx.bonds.callable_oas(drawn, m, clean - 0.5)
    assert spread > 0.0
    assert hlx.bonds.clean_price_at_oas(drawn, m, spread) == pytest.approx(clean - 0.5, abs=1e-8)
