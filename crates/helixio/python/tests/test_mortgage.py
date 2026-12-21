"""Monthly mortgage projections and settlement through the package."""

import datetime as dt
import pickle

import pytest

import helixio as hlx

START = dt.date(2026, 1, 31)
PAY = dt.date(2026, 3, 12)


def pool(**options):
    terms = dict(original_months=180, remaining_months=162, original_balance=800_000.0,
                 factor=0.875, wac=0.058, pass_through=0.052, delay_days=12)
    return hlx.products.mortgage_pool("USD", START, **(terms | options))


@pytest.mark.parametrize("options", [
    {}, {"psa": 100, "cpr": 0.1}, {"cpr": -0.1}, {"cpr": 1.01}, {"psa": float("nan")},
    {"psa": -1}, {"cpr": 0, "factor": 0}, {"psa": 100, "original_balance": float("inf")},
    {"psa": 0, "remaining_months": 181}, {"cpr": 0, "remaining_months": 0},
    {"cpr": 0, "pass_through": 0.07}, {"psa": 100, "wac": -0.02},
])
def test_reject_invalid_terms(options):
    with pytest.raises(ValueError):
        pool(**options)


def test_seasoning_and_scenarios_preserve_the_booked_pool():
    p = pool(psa=125)
    base = hlx.bonds.mortgage_cashflows(p)
    assert p.product().code() == "MortgagePool"
    assert base["loan_month"][0] == 19
    assert base["cpr"][0] == pytest.approx(0.0475)
    assert base["cpr"][11:] == pytest.approx([0.075] * 151)
    assert base["payment_date"][0] == PAY
    assert base["closing_balance"][-1] == 0
    assert min(base["closing_balance"]) >= 0
    assert sum(base["prepayment"]) + sum(base["scheduled_principal"]) == pytest.approx(700_000, abs=1e-7)
    capped = hlx.products.mortgage_scenario(p, psa=2000)
    assert len(hlx.bonds.mortgage_cashflows(capped)) == 7
    assert hlx.bonds.mortgage_wal(capped, START) < hlx.bonds.mortgage_wal(p, START)
    assert hlx.bonds.mortgage_cashflows(p).to_dict() == base.to_dict()


def test_one_payment_and_exhausted_pool():
    p = pool(cpr=1, wac=0, pass_through=0)
    flows = hlx.bonds.mortgage_cashflows(p)
    assert flows["interest"] == [0]
    assert flows["cashflow"] == [700_000]
    assert hlx.bonds.mortgage_price(p, START, 0) == 100
    for y in (-0.01, 0.052, 0.18):
        price = hlx.bonds.mortgage_price(p, START, y)
        assert hlx.bonds.mortgage_yield(p, START, price) == pytest.approx(y, abs=1e-10)
    for verb, args in [(hlx.bonds.mortgage_wal, ()), (hlx.bonds.mortgage_price, (0.05,)),
                       (hlx.bonds.mortgage_yield, (100,))]:
        with pytest.raises(ValueError, match="principal"):
            verb(p, PAY, *args)


def test_book_and_component_pv():
    p = pool(psa=125)
    curve = hlx.curves.DiscountCurve(START, [("2029-01-31", 0.9), ("2045-01-31", 0.45)])
    m = hlx.MarketContext(START).with_discount("USD", curve)
    rows = p.cashflow_records(m)
    assert len(rows) == 3 * 162
    assert sum(rows["pv"]) == pytest.approx(p.npv(m), abs=1e-7)
    book = hlx.Book(market=m).add("pool", p, 2)
    assert book.npv() == pytest.approx(2 * p.npv(m))
    assert book.risk().npv() == pytest.approx(book.npv())
    assert pickle.loads(pickle.dumps(book)).npv() == book.npv()


def test_book_collects_all_three_components_in_the_payment_window():
    from portfolio_desk import D1, LATER, Desk, desk_market

    p = pool(psa=125)
    flows = hlx.bonds.mortgage_cashflows(p)
    expected = sum(value for date, value in zip(flows["payment_date"], flows["cashflow"]) if D1 < date <= LATER)
    assert expected > 0
    book = hlx.Book(market=desk_market(Desk()).on(D1)).add("pool", p, 2.0)
    assert book.explain_pnl(D1, LATER).cash() == pytest.approx(2 * expected, abs=1e-7)


def test_same_month_extra_period_and_scenario():
    p = pool(original_months=3, remaining_months=4, same_month=True, psa=100)
    rows = hlx.bonds.mortgage_cashflows(p)
    assert rows["loan_month"] == [1, 1, 2, 3]
    assert rows["cpr"] == pytest.approx([.002, .002, .004, .006])
    slower = hlx.products.mortgage_scenario(p, psa=50)
    assert hlx.bonds.mortgage_cashflows(slower)["cpr"] == pytest.approx([.001, .001, .002, .003])


def test_quarterly_coupon_calendar_and_snapshot():
    p = pool(remaining_months=6, frequency="Quarterly", day_count="ACT/360",
             delay_days=2, payment_convention="Following", payment_calendar="USNY", cpr=.15)
    restored = pickle.loads(pickle.dumps(p))
    for instrument in (p, hlx.products.mortgage_scenario(restored, cpr=0)):
        flows = hlx.bonds.mortgage_cashflows(instrument)
        assert flows["due_date"] == [dt.date(2026, 4, 30), dt.date(2026, 7, 31)]
        assert flows["payment_date"] == [dt.date(2026, 5, 4), dt.date(2026, 8, 3)]
        assert flows["interest"][0] == pytest.approx(700_000 * .052 * 89 / 360)
        assert flows["closing_balance"][-1] == 0


@pytest.mark.parametrize("kwargs", [
    dict(same_month=True), dict(frequency="Weekly"), dict(frequency="Annual"),
    dict(payment_calendar="INVALID"), dict(remaining_months=183, same_month=True),
])
def test_invalid_mortgage_conventions(kwargs):
    with pytest.raises(ValueError):
        pool(cpr=0, **kwargs)


def test_clean_price_uses_contractual_delay_and_ignores_weekend_roll():
    p = pool(remaining_months=1, delay_days=7, cpr=0, payment_convention="Following")
    settle = dt.date(2026, 2, 10)
    bey = hlx.bonds.mortgage_bond_equivalent_yield(.042)
    assert hlx.bonds.mortgage_monthly_yield(bey) == pytest.approx(.042)
    expected = 100 * (1 + .052 / 12) / (1 + bey / 2) ** (25 / 180) - 100 * .052 * 10 / 360
    assert hlx.bonds.mortgage_sifma_price(p, settle, bey) == pytest.approx(expected, abs=1e-11)
    assert hlx.bonds.mortgage_sifma_yield(p, settle, expected) == pytest.approx(bey, abs=1e-11)


@pytest.mark.parametrize(("frequency", "step"), [
    ("Monthly", 1), ("BiMonthly", 2), ("Quarterly", 3), ("SemiAnnual", 6), ("Annual", 12),
])
def test_refinancing_without_incentive_preserves_contractual_pv(frequency, step):
    p = pool(frequency=frequency, remaining_months=24, original_months=24,
             day_count="ACT/365.FIXED", psa=85, payment_convention="Following")
    curve = hlx.curves.DiscountCurve.flat(START, .03)
    market = hlx.MarketContext(START).with_discount("USD", curve)
    flows = hlx.bonds.mortgage_cashflows(p)
    assert len(flows) == 24 // step
    expected = p.npv(market) / 700_000 * 100
    value = hlx.bonds.mortgage_price_at_oas(p, curve, 0., margin=.2, response=3., volatility=.003)
    assert value == pytest.approx(expected, abs=1e-10)
    assert sum(p.cashflow_records(market)["pv"]) == pytest.approx(p.npv(market), abs=1e-7)
