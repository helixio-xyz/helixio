"""USD financing risk versus independently rebuilt markets and trades."""

import pickle
from datetime import date
from math import exp

import helixio as h
import pytest
import test_bond_trs_conventions as trs
from test_financing_risk import END, START, bond, market

BP = 0.0001
NEW = date(2026, 10, 15)


def rows(report):
    columns = report.to_dict()
    return [dict(zip(columns, row)) for row in zip(*columns.values())]


def value(data, measure):
    matches = [r["value"] for r in data if r["measure"] == measure]
    assert matches, measure
    return sum(matches)


def risk(trade, m, q=1.0):
    return rows(h.Book([("t", trade, q)]).financing_report(m))


def central(price, step=1e-6):
    return (price(step) - price(-step)) / (2 * step)


def repo(start=START, end=END, rate=0.04, haircut=0.1, **terms):
    return h.templates.get("USD-GC-REPO").repo(
        start,
        end,
        side="reverse",
        collateral=bond(),
        price=100.0,
        face=100.0,
        haircut=haircut,
        rate=rate,
        **terms,
    )


def test_repo_ladder_by_pillar_and_term_risk():
    pillars = [date(2026, 4, 15), date(2027, 1, 15)]

    def snapshot(a=0.0, b=0.0):
        points = [(d, exp(-(0.03 + x) * (d - START).days / 365)) for d, x in zip(pillars, (a, b))]
        return market().with_repo_curve("USD", h.curves.DiscountCurve(START, points, "loglinear"))

    m, r = snapshot(), repo()
    data = risk(r, m, -3.0)
    assert {row["currency"] for row in data} == {"USD"}
    nodes = [row for row in data if row["measure"] == "repo_dv01"]
    assert [row["date"] for row in nodes] == pillars
    for row, key in zip(nodes, ("a", "b")):
        expected = central(lambda x, key=key: r.npv(snapshot(**{key: x}))) * -3 * BP
        assert row["value"] == pytest.approx(expected, abs=1e-9)
        assert row["tenor"] == f"{(row['date'] - START).days}D"
    for name, other in [("funding_spread01", repo(rate=0.04 + BP)), ("haircut01", repo(haircut=0.1 + BP))]:
        assert value(data, name) == pytest.approx(-3 * (other.npv(m) - r.npv(m)), abs=1e-10)


def test_trs_spread_haircut_discount_projection_and_standalone_bond():
    def snapshot(d=0.0, f=0.0):
        flat = h.curves.DiscountCurve.flat
        return (
            trs.market()
            .with_discount("USD", flat(trs.START, 0.04 + d))
            .with_projection("USD-SOFR", flat(trs.START, 0.05 + f))
        )

    def build(margin=0.002, haircut=0.2):
        return trs.swap(funding_index="USD-SOFR", funding_gearing=1.0, funding_margin=margin, haircut=haircut)

    t, m = build(), snapshot()
    data = risk(t, m)
    for name, key in [("discount_dv01", "d"), ("funding_dv01", "f")]:
        assert value(data, name) == pytest.approx(
            central(lambda x, key=key: t.npv(snapshot(**{key: x}))) * BP, abs=1e-6
        )
    for name, other in [
        ("funding_spread01", build(margin=0.002 + BP)),
        ("haircut01", build(haircut=0.2 + BP)),
    ]:
        assert value(data, name) == pytest.approx(other.npv(m) - t.npv(m), abs=1e-6)
    bullet = h.products.callable_bond(trs.BOND, [])
    expected = central(lambda x: bullet.npv(snapshot(d=x))) * trs.FACE / 100 * BP
    assert value(data, "bond_dv01") == pytest.approx(expected, abs=1e-6)
    assert "haircut01" not in {r["measure"] for r in risk(trs.swap(funding_notional=500.0), m)}


def test_credit_hazard_bump_on_basket_and_underlying():
    issuer = "ACME/SeniorUnSec/XR14/USD"

    def snapshot(x):
        return trs.market().with_credit_curve(
            issuer, h.curves.SurvivalCurve.flat_hazard(trs.START, 0.02 + x), 0.4
        )

    t = h.products.bond_basket_total_return_swap(
        [{"bond": trs.BOND, "weight": 1.0, "initial_price": 100.0, "issuer": issuer}],
        notional=trs.FACE,
        reset_schedule=[trs.START, trs.END],
        repo_key="GC",
        funding_margin=0.04,
        funding_gearing=0.0,
    )
    data = risk(t, snapshot(0.0))
    for key, inst, q in [("cs01", t, 1.0), ("bond_cs01", trs.BOND.issued_by(issuer), trs.FACE / 100)]:
        assert value(data, key) == pytest.approx(
            central(lambda x, inst=inst: inst.npv(snapshot(x))) * BP * q, abs=1e-5
        )


def test_xccy_fx_delta_and_successor_reset():
    t = trs.swap(funding_currency="EUR", fx_rate=0.9, independent_amount=0.2)

    def usd(x):
        m = trs.foreign_market(spot=1.08 + x)
        return t.npv(m) * m.fx_rate_today("EUR", "USD")

    data = risk(t, trs.foreign_market())
    assert value(data, "fx_delta") == pytest.approx(central(usd), abs=1e-3)
    trade = h.Trade("t", t, 1.0)
    with pytest.raises(ValueError, match="fx_rate"):
        trade.lifecycle.reset_trs(trs.RESET, [99.0])
    successor = trade.lifecycle.reset_trs(trs.RESET, [99.0], fx_rate=0.88, haircut=0.1, funding_margin=0.037)
    other = h.products.bond_total_return_swap(
        trs.BOND,
        notional=trs.FACE,
        initial_price=99.0,
        reset_schedule=[trs.RESET, trs.END],
        repo_key="GC",
        funding_currency="EUR",
        fx_rate=0.88,
        funding_rate=0.037,
        independent_amount=0.2,
        haircut=0.1,
    )
    m = trs.foreign_market(trs.RESET)
    assert successor.instrument.npv(m) == pytest.approx(other.npv(m))
    assert h.bonds.trs_funding(successor.instrument) == h.bonds.trs_funding(other)


def test_portfolio_margin_grouping_and_duplicate_ids():
    a = h.Book([("r", repo(), 2.0)], name="A")
    b = h.Book([("s", repo(), -1.0)], name="B")
    p = h.Portfolio([a, b])
    args = {"counterparties": {"r": "C", "s": "C"}, "variation_margin": {"r": 10.0}}
    for by in ("book", "book_counterparty", "trade", "counterparty", "total"):
        data = rows(p.financing_report(market(), by=by, **args))
        assert value(data, "npv") == pytest.approx(repo().npv(market()))
        assert value(data, "net_exposure") == pytest.approx(value(data, "exposure") - 10.0)
        assert value(data, "repo_dv01") == pytest.approx(value(risk(repo(), market()), "repo_dv01"))
        assert {r["book"] for r in data} == (
            {"A", "B"} if by in ("trade", "book", "book_counterparty") else {""}
        )
        assert len([r for r in data if r["measure"] == "npv"]) == (
            1 if by in ("counterparty", "total") else 2
        )
    duplicate = h.Portfolio([a, a])
    assert {r["position"] for r in rows(duplicate.financing_report(market()))} == {1.0, 2.0}
    with pytest.raises(Exception, match="ambiguous"):
        duplicate.financing_report(market(), counterparties={"r": "X"})
    with pytest.raises(Exception, match="missing counterparty"):
        h.Book([("t", trs.swap(), 1.0)]).financing_report(trs.market(), by="counterparty")


def test_market_unwind_and_repo_amendments():
    trade = h.Trade("r", repo(), -2.0)
    m = market(day=date(2026, 2, 10))
    pay = date(2026, 2, 12)
    cut = trade.lifecycle.unwind_at_market(m, settlement_date=pay, cost_basis_usd=-43.0, notional=45.0)
    expected = -0.5 * trade.instrument.npv(m) * exp(0.04 * 2 / 365)
    assert cut.lifecycle.events(as_of=pay).to_dict()["realized_pnl_usd"] == pytest.approx([expected + 43.0])
    assert cut.quantity == -1.5
    assert cut.lifecycle.unwind_at_market(m, cost_basis_usd=0.0).quantity == 0.0
    assert value(rows(h.Book([cut]).financing_report(market())), "npv") == pytest.approx(
        -2 * repo().npv(market())
    )
    extended = cut.lifecycle.extend_repo(NEW)
    assert extended.instrument.npv(m) == pytest.approx(repo(end=NEW).npv(m))
    assert extended.lifecycle.at(as_of=START).quantity == -2.0
    assert extended.lifecycle.reprice_repo(rate=0.07).instrument.npv(m) == pytest.approx(
        repo(end=NEW, rate=0.07).npv(m)
    )
    rolled = cut.lifecycle.roll_repo(NEW, rate=0.05)
    assert rolled.quantity == -1.5 and not len(rolled.lifecycle.events(as_of=NEW))
    assert rolled.instrument.npv(market(day=END)) == pytest.approx(repo(END, NEW, 0.05).npv(market(day=END)))
    assert (
        pickle.loads(pickle.dumps(extended)).lifecycle.events(as_of=pay).to_dict()
        == cut.lifecycle.events(as_of=pay).to_dict()
    )
    with pytest.raises(ValueError):
        cut.lifecycle.extend_repo(END)
    with pytest.raises(ValueError):
        cut.lifecycle.reprice_repo(spread=0.03)
    with pytest.raises(ValueError):
        cut.lifecycle.extend_repo(date(2031, 1, 1))


@pytest.mark.parametrize(
    "day,prices", [(trs.START, [100.0]), (trs.END, [100.0]), (trs.RESET, []), (trs.RESET, [0.0])]
)
def test_invalid_reset(day, prices):
    with pytest.raises(ValueError):
        h.Trade("t", trs.swap(), 1.0).lifecycle.reset_trs(day, prices)


def test_matured_repo_releases_collateral_risk():
    data = risk(repo(), market(day=END))
    assert value(data, "exposure") == pytest.approx(0.0)
    assert not {"bond_dv01", "haircut01", "funding_spread01"} & {r["measure"] for r in data}


def test_floating_repo_extends_strips_and_keeps_interim_payment():
    import test_repo as r

    m = r.market()
    mid = date(2026, 8, 14)
    end = date(2026, 11, 30)
    terms = {"rate": None, "spread": 0.0004, "interest_dates": [mid]}
    t = h.Trade("r", r.reverse(**terms), 1.0)
    extended = t.lifecycle.extend_repo(end).lifecycle.reprice_repo(spread=0.0005)
    expected = h.templates.get("USD-GC-REPO").repo(
        date(2026, 7, 2),
        end,
        side="reverse",
        collateral=r.bond(),
        price=99.5,
        face=10_000_000.0,
        isin=r.ISIN,
        spread=0.0005,
        interest_dates=[mid],
    )
    actual = extended.instrument.cashflow_records(m).to_dict()
    reference = expected.cashflow_records(m).to_dict()
    assert actual["payment_date"] == reference["payment_date"]
    for name in ("rate", "pv", "amount", "year_fraction"):
        assert actual[name] == pytest.approx(reference[name], nan_ok=True)
    assert value(risk(t.instrument, m), "funding_spread01") == pytest.approx(
        r.reverse(**dict(terms, spread=0.0005)).npv(m) - t.instrument.npv(m), abs=1e-6
    )


def test_reset_replaces_explicit_funding_and_keeps_remaining_signed_units():
    t = h.Trade("t", trs.swap(funding_notional=500_000.0, independent_amount=0.2), -2.0)
    partial = t.lifecycle.unwind_at_market(trs.market(), notional=trs.FACE / 2, cost_basis_usd=0.0)
    reset = partial.lifecycle.reset_trs(trs.RESET, [100.0], haircut=0.2)
    assert reset.quantity == reset.lifecycle.original_quantity == -1.5
    expected = trs.swap(reset_schedule=[trs.RESET, trs.END], haircut=0.2, independent_amount=0.2)
    assert h.bonds.trs_funding(reset.instrument) == h.bonds.trs_funding(expected)
    with pytest.raises(ValueError):
        partial.lifecycle.reset_trs(trs.RESET, [100.0], haircut=0.1, funding_notional=500.0)


def test_equity_and_multi_bond_successors():
    def eq(dates, level):
        return h.products.equity_total_return_swap(
            "SYN", "USD", quantity=2.0, initial_price=level, reset_schedule=dates, funding_rate=0.04
        )

    def basket(dates, a, b):
        return h.products.bond_basket_total_return_swap(
            [{"bond": trs.BOND, "weight": 0.6, "initial_price": a}, {"bond": trs.BOND, "weight": 0.4, "initial_price": b}],
            notional=trs.FACE,
            reset_schedule=dates,
            repo_key="GC",
            funding_gearing=0.0,
            funding_margin=0.04,
        )

    m = trs.market(trs.RESET).with_equity_spot("SYN", 103.0)
    for build, original, levels in [(eq, [100.0], [101.0]), (basket, [100.0, 100.0], [101.0, 98.0])]:
        trade = h.Trade("t", build([trs.START, trs.RESET, trs.END], *original), 1.0)
        successor = trade.lifecycle.reset_trs(trs.RESET, levels)
        expected = build([trs.RESET, trs.END], *levels)
        assert successor.instrument.npv(m) == pytest.approx(expected.npv(m))


def test_foreign_repo_fx_delta_and_extension_keep_original_fx_sizing():
    def build(end):
        return h.templates.get("EUR-GC-REPO").repo(
            START,
            end,
            side="reverse",
            collateral=bond(),
            price=99.5,
            face=1e6,
            rate=0.02,
            haircut=0.10,
            fx_rate=0.92,
        )

    def usd(x):
        m = market(fx=1.1 + x)
        return build(END).npv(m) * m.fx_rate_today("EUR", "USD")

    data = risk(build(END), market())
    assert value(data, "fx_delta") == pytest.approx(central(usd), abs=1e-3)
    extended = h.Trade("x", build(END), 1.0).lifecycle.extend_repo(NEW)
    assert extended.instrument.npv(market()) == pytest.approx(build(NEW).npv(market()))
    assert value(risk(extended.instrument, market()), "funding_amount") == pytest.approx(
        value(data, "funding_amount")
    )


def test_tri_party_roll_keeps_allocations_and_repo_risk():
    def build(start, end):
        return h.templates.get("USD-GC-REPO").tri_party_repo(
            start,
            end,
            side="reverse",
            cash=100.0,
            repo_key="USD",
            allocation=[(bond(), 60.0, 0.02), (bond(), 50.0, 0.05)],
            rate=0.03,
        )

    t = h.Trade("x", build(START, END), 1.0)
    rolled = t.lifecycle.roll_repo(NEW)
    m = market(day=END)
    assert rolled.instrument.npv(m) == pytest.approx(build(END, NEW).npv(m))
    assert value(risk(rolled.instrument, m), "bond_dv01") == pytest.approx(
        value(risk(build(END, NEW), m), "bond_dv01")
    )


def test_bond_forward_market_unwind_closes_risk_and_preserves_history():
    fwd = h.products.bond_forward(
        bond(), notional=100.0, strike=99.0, forward_date=END, settlement_date=END, repo_key="USD"
    )
    m = market(day=date(2026, 2, 10))
    before = risk(fwd, m)
    assert value(before, "repo_dv01") != 0.0
    close = h.Trade("f", fwd, 2.0).lifecycle.unwind_at_market(m, cost_basis_usd=0.0)
    assert close.lifecycle.events(as_of=END).to_dict()["settled_usd"] == pytest.approx([2 * fwd.npv(m)])
    assert len(h.Book([close]).financing_report(m)) == 0
    assert len(h.Book([close]).financing_report(market())) > 0
