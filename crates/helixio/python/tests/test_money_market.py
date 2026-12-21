"""The money market: one product, booked as a deposit or as a loan.

Either kind takes one coupon or many, a hand-written schedule, a fixed rate or
an index plus a spread, amortisation, a credit link and exercise rights.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
REF = D(2025, 6, 2)
ACME = "ACME/SeniorUnSec/XR14/USD"
# Three uneven periods, written out date by date.
DATES = [D(2025, 7, 1), D(2025, 10, 1), D(2026, 3, 2), D(2026, 7, 1)]


def curve() -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(REF, [(D(2035, 6, 4), 0.68)], "loglinear")


def market() -> hlx.MarketContext:
    return hlx.MarketContext(REF).with_discount("USD", curve()).with_projection("USD-SOFR", curve())


def trade(kind: str, direction: str = "lend", **terms) -> hlx.Instrument:
    terms.setdefault("rate", 0.045)
    return hlx.products.money_market(
        hlx.dates.Schedule.from_dates(DATES), "USD", kind=kind, direction=direction, notional=1e6,
        day_count="ACT/360", **terms)


def test_a_deposit_and_a_loan_are_one_product():
    m = market()
    deposit, loan = trade("deposit"), trade("loan")
    assert deposit.product() == loan.product() == hlx.products.ProductKind.MoneyMarket
    assert deposit.npv(m) == loan.npv(m)
    assert deposit.par_rate(m) == loan.par_rate(m)
    assert trade("deposit", "borrow").npv(m) == -deposit.npv(m)
    assert dict(deposit.contract_dates()) == {"start": DATES[0], "maturity": DATES[-1]}


def test_a_deposit_pays_many_coupons_on_a_written_schedule():
    m = market()
    rows = trade("deposit").cashflow_records(m).to_dict()
    coupons = [i for i, kind in enumerate(rows["kind"]) if kind == "Fixed"]
    assert [rows["payment_date"][i] for i in coupons] == DATES[1:]
    for i in coupons:
        days = (rows["accrual_end"][i] - rows["accrual_start"][i]).days
        assert rows["amount"][i] == pytest.approx(1e6 * 0.045 * days / 360.0, rel=1e-14)
    assert sum(rows["pv"]) == pytest.approx(trade("deposit").npv(m), rel=1e-12)


def test_either_kind_amortises_and_floats():
    m = market()
    for kind in ("deposit", "loan"):
        amortising = trade(kind, amortisation="Straight-Line").cashflow_records(m).to_dict()
        outstanding = [n for k, n in zip(amortising["kind"], amortising["notional"]) if k == "Fixed"]
        assert outstanding == pytest.approx([1e6, 1e6 * 2 / 3, 1e6 / 3], rel=1e-15)
        floating = trade(kind, rate=None, index="USD-SOFR", spread=0.01)
        flat = trade(kind, rate=None, index="USD-SOFR")
        assert floating.npv(m) > flat.npv(m)
        assert floating.par_spread(m) == pytest.approx(flat.par_spread(m), abs=1e-12)
    # On a fixed trade the spread to par is the par rate less the stated rate.
    fixed = trade("loan")
    assert fixed.par_spread(m) == pytest.approx(fixed.par_rate(m) - 0.045, abs=1e-15)


def test_a_template_drafts_either_kind_with_interest_dates():
    m = market()
    depos = hlx.templates.get("USD-SOFR-DEPO")
    terms = dict(direction="lend", rate=0.045, notional=1e6)
    one = depos.money_market(DATES[0], DATES[-1], kind="deposit", **terms)
    many = depos.money_market(DATES[0], DATES[-1], kind="deposit", interest_dates=DATES[1:-1], **terms)
    assert many.npv(m) == trade("deposit").npv(m)
    assert many.npv(m) != one.npv(m)
    assert depos.money_market(DATES[0], DATES[-1], kind="loan", interest_dates=DATES[1:-1], **terms).npv(m) == many.npv(m)
    with pytest.raises(ValueError, match="interest_dates"):
        depos.money_market(DATES[0], DATES[-1], kind="deposit", interest_dates=[DATES[-1]], **terms)


def test_the_kind_settles_the_principal_dated_the_valuation_date():
    """The one convention the kind carries: a deposit placed today is still to
    settle, so at the market rate it is worth nothing; a loan dated today has
    been drawn, and is worth what comes back."""
    m = market()
    depos = hlx.templates.get("USD-SOFR-DEPO")
    terms = dict(direction="lend", rate=0.045, notional=1e6)
    deposit = depos.money_market(REF, D(2025, 12, 2), kind="deposit", **terms)
    loan = depos.money_market(REF, D(2025, 12, 2), kind="loan", **terms)
    par = deposit.par_rate(m)
    assert par == loan.par_rate(m)
    at_par = dict(terms, rate=par)
    assert depos.money_market(REF, D(2025, 12, 2), kind="deposit", **at_par).npv(m) == pytest.approx(0.0, abs=1e-8)
    assert loan.npv(m) == pytest.approx(deposit.npv(m) + 1e6, rel=1e-12)


def test_a_credit_link_takes_either_kind_and_any_schedule():
    risky = market().with_credit_curve(ACME, hlx.curves.SurvivalCurve.flat_hazard(REF, 0.02), 0.4)
    safe = market().with_credit_curve(ACME, hlx.curves.SurvivalCurve.flat_hazard(REF, 0.0), 0.4)
    values = {}
    for kind in ("deposit", "loan"):
        linked = hlx.products.credit_linked_money_market(trade(kind, amortisation="Straight-Line"), ACME)
        assert linked.product().code() == "CreditLinkedMoneyMarket"
        plain = trade(kind, amortisation="Straight-Line")
        assert linked.npv(risky) < plain.npv(risky)
        assert linked.npv(safe) == pytest.approx(plain.npv(safe), rel=1e-12)
        assert linked.par_rate(risky) > plain.par_rate(risky)
        values[kind] = linked.npv(risky)
    assert values["deposit"] == values["loan"]
    with pytest.raises(ValueError, match="takes a money-market trade"):
        hlx.products.credit_linked_money_market(
            hlx.products.callable_money_market(trade("loan"), [{"date": DATES[1], "price": 100.0, "kind": "call"}]), ACME)


def test_a_callable_trade_takes_its_credit_either_way():
    m = (
        market()
        .with_hull_white("USD", 0.03, 0.01)
        .with_credit_curve(ACME, hlx.curves.SurvivalCurve.flat_hazard(REF, 0.02), 0.4)
    )
    calls = [{"date": DATES[1], "price": 100.0, "kind": "call"}, {"date": DATES[2], "price": 100.0, "kind": "call"}]
    plain = hlx.products.callable_money_market(trade("deposit"), calls)
    named = hlx.products.callable_money_market(trade("deposit"), calls, ACME)
    linked = hlx.products.callable_money_market(
        hlx.products.credit_linked_money_market(trade("deposit"), ACME), calls)
    assert plain.product().code() == "CallableMoneyMarket"
    assert named.npv(m) == linked.npv(m)
    assert named.npv(m) < plain.npv(m) <= trade("deposit").npv(m)


def test_the_kind_and_the_direction_are_stated():
    schedule = hlx.dates.Schedule.from_dates(DATES)
    terms = dict(notional=1e6, rate=0.045, day_count="ACT/360")
    with pytest.raises(TypeError):
        hlx.products.money_market(schedule, "USD", kind="deposit", **terms)
    with pytest.raises(TypeError):
        hlx.products.money_market(schedule, "USD", direction="lend", **terms)
    with pytest.raises(ValueError, match="money-market kind"):
        hlx.products.money_market(schedule, "USD", kind="bond", direction="lend", **terms)
    with pytest.raises(ValueError, match="money-market direction"):
        hlx.products.money_market(schedule, "USD", kind="loan", direction="pay", **terms)
    by_member = hlx.products.money_market(
        schedule, "USD", kind=hlx.products.MoneyMarketKind.Loan,
        direction=hlx.products.MoneyMarketDirection.Borrow, **terms)
    assert by_member.npv(market()) == trade("loan", "borrow").npv(market())


def test_an_annuity_pays_a_level_amount():
    m = market()
    schedule = hlx.dates.Schedule.from_dates([D(2026 + i, 1, 1) for i in range(5)])
    terms = dict(kind="loan", direction="lend", notional=1e6, rate=0.06, day_count="30/360")
    annuity = hlx.products.money_market(schedule, "USD", amortisation="Annuity", **terms)
    rows = annuity.cashflow_records(m).to_dict()
    paid: dict[datetime.date, float] = {}
    for date, amount in zip(rows["payment_date"][1:], rows["amount"][1:]):
        paid[date] = paid.get(date, 0.0) + amount
    level = 1e6 * 0.06 / (1.0 - 1.06**-4)
    assert list(paid.values()) == pytest.approx([level] * 4, rel=1e-12)
    by_member = hlx.products.money_market(
        schedule, "USD", amortisation=hlx.products.Amortisation.Annuity, **terms)
    assert by_member.npv(m) == annuity.npv(m)
    # Less principal outstanding than the bullet, more than the straight line early on.
    line = hlx.products.money_market(schedule, "USD", amortisation="Straight-Line", **terms)
    bullet = hlx.products.money_market(schedule, "USD", **terms)
    assert line.npv(m) < annuity.npv(m) < bullet.npv(m)
    with pytest.raises(ValueError, match="struck at a fixed rate"):
        hlx.products.money_market(
            schedule, "USD", kind="loan", direction="lend", notional=1e6, index="USD-SOFR",
            day_count="ACT/360", amortisation="Annuity")


def test_a_stated_profile_amortises_either_kind():
    m = market()
    schedule = hlx.dates.Schedule.from_dates([D(2026 + i, 1, 1) for i in range(5)])
    terms = dict(direction="lend", notional=1e6, rate=0.05, day_count="30/360")
    # Interest only for two years, a quarter repaid, then a balloon.
    profile = [1.0, 1.0, 0.75, 0.75]
    for kind in ("deposit", "loan"):
        sculpted = hlx.products.money_market(schedule, "USD", kind=kind, outstanding=profile, **terms)
        rows = sculpted.cashflow_records(m).to_dict()
        fixed = [n for k, n in zip(rows["kind"], rows["notional"]) if k == "Fixed"]
        repaid = [a for k, a in zip(rows["kind"], rows["amount"]) if k == "Redemption"][1:]
        assert fixed == [1e6, 1e6, 7.5e5, 7.5e5]
        assert repaid == [2.5e5, 7.5e5]
    line = hlx.products.money_market(schedule, "USD", kind="loan", amortisation="Straight-Line", **terms)
    stated = hlx.products.money_market(schedule, "USD", kind="loan", outstanding=[1.0, 0.75, 0.5, 0.25], **terms)
    assert stated.npv(m) == pytest.approx(line.npv(m), rel=1e-14)
    bullet = hlx.products.money_market(schedule, "USD", kind="loan", **terms)
    assert hlx.products.money_market(schedule, "USD", kind="loan", outstanding=[1.0] * 4, **terms).npv(m) == bullet.npv(m)
    with pytest.raises(ValueError, match="one entry per interest period"):
        hlx.products.money_market(schedule, "USD", kind="loan", outstanding=[1.0, 0.5], **terms)
    with pytest.raises(ValueError, match="finite and positive"):
        hlx.products.money_market(schedule, "USD", kind="loan", outstanding=[1.0, 0.5, 0.0, 0.1], **terms)
    with pytest.raises(ValueError, match="starts at 1.0"):
        hlx.products.money_market(schedule, "USD", kind="loan", outstanding=[0.5, 1.0, 1.5, 2.0], **terms)
    with pytest.raises(ValueError, match="one of amortisation and outstanding"):
        hlx.products.money_market(
            schedule, "USD", kind="loan", amortisation="Annuity", outstanding=profile, **terms)


def test_a_rising_profile_accretes_either_kind():
    m = market()
    schedule = hlx.dates.Schedule.from_dates([D(2026 + i, 1, 1) for i in range(5)])
    terms = dict(direction="lend", notional=1e6, rate=0.05, day_count="30/360")
    # Drawn in stages to twice the first drawing, then part repaid.
    profile = [1.0, 1.5, 2.0, 1.2]
    for kind in ("deposit", "loan"):
        staged = hlx.products.money_market(schedule, "USD", kind=kind, outstanding=profile, **terms)
        rows = staged.cashflow_records(m).to_dict()
        fixed = [(n, a) for k, n, a in zip(rows["kind"], rows["notional"], rows["amount"]) if k == "Fixed"]
        moved = [a for k, a in zip(rows["kind"], rows["amount"]) if k == "Redemption"][1:]
        # Interest on each period's balance; a rise is drawn, a fall repaid.
        assert [n for n, _ in fixed] == [1e6, 1.5e6, 2e6, 1.2e6]
        assert [a for _, a in fixed] == pytest.approx([5e4, 7.5e4, 1e5, 6e4])
        assert moved == [-5e5, -5e5, 8e5, 1.2e6]
        assert sum(moved) == pytest.approx(1e6)
    # The borrower is the lender's mirror, and the fair rate zeroes the value.
    lent = hlx.products.money_market(schedule, "USD", kind="loan", outstanding=profile, **terms)
    borrowed = hlx.products.money_market(
        schedule, "USD", kind="loan", outstanding=profile, **{**terms, "direction": "borrow"})
    assert borrowed.npv(m) == pytest.approx(-lent.npv(m), rel=1e-14)
    at_par = hlx.products.money_market(
        schedule, "USD", kind="loan", outstanding=profile, **{**terms, "rate": lent.par_rate(m)})
    assert abs(at_par.npv(m)) < 1e-6
