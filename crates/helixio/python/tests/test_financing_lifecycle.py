"""Financing unwind quantities, closed-slice economics and dated cash."""
from datetime import date

import pytest

import helixio as h
from test_financing_risk import START, END, bond, margin_book, market

CLOSE = date(2026, 2, 10)
PAY = date(2026, 2, 12)
LATER = date(2026, 3, 10)


def unwind(history, trade="long", size=None, day=CLOSE, pay=PAY, cash=51., basis=50.):
    return history.unwind(trade, effective_date=day, settlement_date=pay, notional=size,
                          settlement_usd=cash, cost_basis_usd=basis)


def test_history_preserves_book_and_separates_cash_from_realized_pnl():
    swap = h.products.bond_total_return_swap(
        bond(), notional=100., initial_price=100., reset_schedule=[START, END],
        repo_key="USD", independent_amount=.2, funding_rate=.04)
    book = h.Book([("long", swap, 2.), ("short", swap, -1.)], market=market(day=CLOSE))
    original = book.financing_lifecycle()
    partial = unwind(original, size=50.)
    history = unwind(partial, day=LATER, pay=LATER, cash=147., basis=150.)
    assert isinstance(history, h.FinancingLifecycle)
    assert len(original.events(as_of=LATER)) == len(history.events(as_of=START)) == 0
    assert [t.quantity for t in history.book_at(as_of=START).trades()] == [2., -1.]
    assert [t.quantity for t in book.trades()] == [2., -1.]
    assert [t.quantity for t in partial.book_at(as_of=LATER).trades()] == [1.5, -1.]
    assert [t.id for t in history.book_at(as_of=LATER).trades()] == ["short"]
    snapshot = history.book_at(as_of=CLOSE)
    assert snapshot.npv() == pytest.approx(.5 * book.npv())
    rows = snapshot.risk().financing_risk(opening=market()).to_dict()
    assert rows["cash_out"] == [120., -80.]
    assert rows["independent_amount"] == [30., -20.]
    assert rows["exposure"][0] == pytest.approx(-1.5 * rows["exposure"][1])
    pending = history.events(as_of=CLOSE).to_dict()
    assert pending["realized_pnl_usd"] == [1.]
    assert pending["pending_usd"] == [51.]
    assert pending["settled_usd"] == [0.]
    assert history.events(as_of=PAY).to_dict()["settled_usd"] == [51.]
    paid = history.events(as_of=LATER).to_dict()
    assert paid["event"] == ["partial_unwind", "full_unwind"]
    assert paid["effective_date"] == [CLOSE, LATER]
    assert paid["settlement_date"] == [PAY, LATER]
    assert paid["notional"] == [50., 150.]
    assert paid["remaining_notional"] == [150., 0.]
    assert paid["pending_usd"] == [0., 0.]
    assert paid["settled_usd"] == [51., 147.]
    assert paid["realized_pnl_usd"] == [1., -3.]


@pytest.mark.parametrize("side,end", [("repo", END), ("reverse", END), ("reverse", "open")])
def test_repo_uses_cash_after_haircut_and_keeps_signed_quantity(side, end):
    repo = h.templates.get("USD-GC-REPO").repo(
        START, end, side=side, collateral=bond(), price=100., face=100., haircut=.1, rate=.04)
    book = h.Book([("R", repo, -2.)], market=market(day=CLOSE))
    history = unwind(book.financing_lifecycle(), "R", 45., cash=-44., basis=-45.)
    rows = history.events(as_of=PAY).to_dict()
    assert rows["remaining_notional"] == pytest.approx([135.])
    assert rows["remaining_quantity"] == pytest.approx([-1.5])
    assert rows["realized_pnl_usd"] == [1.]
    snapshot = history.book_at(as_of=CLOSE)
    assert snapshot.npv() == pytest.approx(.75 * book.npv())
    assert abs(snapshot.financing_risk().to_dict()["cash_out"][0]) == pytest.approx(135.)


def test_multiple_products_sort_events_without_changing_booking_order():
    forward = h.products.bond_forward(bond("EUR"), notional=100., strike=95., forward_date=END,
                                      settlement_date=END, repo_key="EUR")
    equity = h.products.equity_total_return_swap(
        "A", "USD", quantity=10., initial_price=20., reset_schedule=[START, END])
    book = h.Book([("F", forward, 3.), ("E", equity, 1.)])
    history = unwind(book.financing_lifecycle(), "F", 100., LATER, LATER)
    history = unwind(history, "E", 50.)
    history = unwind(history, "E", 150.)
    rows = history.events(as_of=LATER).to_dict()
    assert rows["trade"] == ["E", "E", "F"]
    assert rows["notional_currency"] == ["USD", "USD", "EUR"]
    assert rows["remaining_quantity"] == [.75, 0., 2.]
    assert [t.quantity for t in history.book_at(as_of=LATER).trades()] == [2.]
    assert unwind(history, "F", day=LATER, pay=LATER).book_at(as_of=LATER).trades() == []


def test_invalid_unwinds_are_atomic():
    history = unwind(margin_book().financing_lifecycle(), size=50.)
    for kwargs, reason in [
        (dict(size=151.), "exceed"), (dict(size=-1.), "positive"),
        (dict(size=float("nan")), "positive"), (dict(cash=float("inf")), "finite"),
        (dict(day=START), "order"), (dict(pay=START), "precedes"),
        (dict(day=END, pay=END), "contract term"), (dict(trade="absent"), "unknown"),
    ]:
        with pytest.raises(ValueError, match=reason):
            unwind(history, **kwargs)
    with pytest.raises(ValueError, match="ambiguous"):
        unwind(margin_book(("long", "long")).financing_lifecycle())
    with pytest.raises(ValueError, match="fully unwound"):
        unwind(unwind(history))
    assert history.events(as_of=PAY).to_dict()["remaining_notional"] == [150.]


def test_funding_currency_is_distinct_from_bond_face_and_usd_closeout():
    repo = h.templates.get("EUR-GC-REPO").repo(
        START, END, side="reverse", collateral=bond(), price=100., face=100.,
        rate=.02, fx_rate=.8, haircut=.1)
    tri = h.templates.get("USD-GC-REPO").tri_party_repo(
        START, END, side="repo", cash=90., repo_key="USD", allocation=[(bond(), 110., .05)],
        rate=.04)
    swap = h.products.bond_total_return_swap(
        bond(), notional=100., initial_price=100., reset_schedule=[START, END],
        repo_key="USD", funding_currency="EUR", fx_rate=.8, funding_rate=.02)
    history = h.Book([("R", repo, 1.), ("T", tri, 1.), ("S", swap, 1.)]).financing_lifecycle()
    for name, size in [("R", 36.), ("T", 45.), ("S", 50.)]:
        history = unwind(history, name, size, cash=2., basis=0.)
    rows = history.events(as_of=CLOSE).to_dict()
    assert rows["notional_currency"] == ["EUR", "USD", "USD"]
    assert rows["remaining_notional"] == pytest.approx([36., 45., 50.])
    assert rows["remaining_quantity"] == pytest.approx([.5, .5, .5])
    assert rows["pending_usd"] == [2., 2., 2.]


def test_trade_owns_history_through_rebooking_slicing_and_pickle():
    import pickle

    original = margin_book()["long"]
    changed = original.lifecycle.unwind(
        effective_date=CLOSE, settlement_date=PAY, notional=50.,
        settlement_usd=51., cost_basis_usd=50.)
    assert isinstance(changed, h.Trade)
    assert tuple(changed) == (changed.id, changed.instrument, 1.5)
    assert original.quantity == 2.
    assert len(original.lifecycle.events(as_of=PAY)) == 0
    assert changed.lifecycle.original_quantity == 2.
    assert changed.lifecycle.at(as_of=START).quantity == 2.
    assert len(changed.lifecycle.at(as_of=START).lifecycle.events(as_of=PAY)) == 0
    assert changed.lifecycle.at(as_of=CLOSE).quantity == 1.5
    expected = changed.lifecycle.events(as_of=CLOSE).to_dict()
    assert expected["pending_usd"] == [51.]
    book = h.Book([changed])
    for position in [book["long"], book.trades()[0], next(iter(book)),
                     h.Book().extend(book.trades())["long"],
                     book.through(h.Lens.id_prefix("lo"))["long"],
                     pickle.loads(pickle.dumps(changed)),
                     pickle.loads(pickle.dumps(book))["long"]]:
        assert position.lifecycle.events(as_of=CLOSE).to_dict() == expected
        assert position.lifecycle.original_quantity == 2.
    history = book.financing_lifecycle()
    assert history.events(as_of=CLOSE).to_dict() == expected
    assert history.book_at(as_of=START)["long"].quantity == 2.
    assert history.book_at(as_of=PAY)["long"].lifecycle.events(as_of=CLOSE).to_dict() == expected
    done = changed.lifecycle.unwind(effective_date=LATER, settlement_date=LATER,
                                    settlement_usd=148., cost_basis_usd=150.)
    assert done.quantity == 0.
    assert done.lifecycle.at(as_of=LATER) is None
    assert done.lifecycle.at(as_of=PAY).quantity == 1.5
    assert done.lifecycle.events(as_of=LATER).to_dict()["realized_pnl_usd"] == [1., -2.]


def test_shared_instrument_duplicate_id_has_independent_trade_history_and_risk():
    trade = h.Trade("R", h.templates.get("USD-GC-REPO").repo(
        START, END, side="reverse", collateral=bond(), price=100., face=100., rate=.04), 1.)
    changed = trade.lifecycle.unwind(effective_date=CLOSE, settlement_date=PAY,
                                     notional=25., settlement_usd=25.5, cost_basis_usd=25.)
    for date_, units in [(START, 1.), (CLOSE, .75)]:
        m = market(day=date_)
        book = h.Book([changed, trade], market=m)
        first, second = book.trades()
        assert len(first.lifecycle.events(as_of=PAY)) == 1
        assert len(second.lifecycle.events(as_of=PAY)) == 0
        assert book.npv() == pytest.approx((1. + units) * trade.instrument.npv(m))
        assert book.risk().financing_risk().to_dict()["cash_out"] == pytest.approx([100.*units, 100.])
