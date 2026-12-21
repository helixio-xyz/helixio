"""P&L attribution through the package on the core's fixture — a EUR
overnight swap reported in USD against a EUR curve and the EURUSD spot — and
the book's scenario value.

P&L attribution runs through the package; the
book values under a scenario and reports in a currency.
"""

import datetime

import pytest

import helixio as hlx

from support import NOTIONAL, on

R = datetime.date(2026, 1, 1)
PILLARS = [
    (datetime.date(2027, 1, 1), 0.9800),
    (datetime.date(2029, 1, 1), 0.9300),
    (datetime.date(2031, 1, 1), 0.8800),
    (datetime.date(2036, 1, 1), 0.7600),
]


def market(shift: float, spot: float) -> hlx.MarketContext:
    curve = hlx.curves.DiscountCurve(R, [(date, df - shift) for date, df in PILLARS])
    # The quote settles at spot, so reporting in USD carries it through both
    # currencies' curves; one curve under both keeps today's rate the quote.
    return (
        hlx.MarketContext(R)
        .with_discount("EUR", curve)
        .with_discount("USD", curve)
        .with_projection("EUR-ESTR", curve)
        .with_fx_rates([("EUR", "USD", spot)])
    )


@pytest.fixture(scope="module")
def book() -> hlx.Book:
    swap = hlx.products.vanilla_swap("EUR", R, datetime.date(2031, 1, 1), fixed_rate=0.025, index="EUR-ESTR", notional=NOTIONAL, side="receiver")
    return hlx.Book().add("EUR-001", swap, 1.0).reporting_in("USD")


def test_the_book_reports_in_usd_and_values_under_a_scenario(book):
    m = market(0.0, 1.08)
    eur_book = hlx.Book().add("EUR-001", hlx.products.vanilla_swap("EUR", R, datetime.date(2031, 1, 1), fixed_rate=0.025, index="EUR-ESTR", notional=NOTIONAL, side="receiver"), 1.0)
    assert abs(on(book, m).npv() - 1.08 * on(eur_book, m).npv()) < 1e-6
    assert on(book, m).under(hlx.Scenario("still")).npv() == on(book, m).npv()
    # A receiver of fixed loses when every rate curve's zero rate rises. Adding
    # the shift to discount log discount factors instead would rescale the
    # value rather than move the rates.
    up = hlx.Scenario("up 1bp").shift("rate", 0.0001)
    assert on(book, m).under(up).npv() < on(book, m).npv()
    assert on(book, m).under(up).npv() == on(book, m.under(up)).npv()


def test_the_predicted_explain_is_first_order_plus_one_quadratic_pass(book):
    before, after = market(0.0, 1.08), market(0.002, 1.10)
    predicted = hlx.risk.predicted_pnl(book, before, after)
    assert predicted.before() == on(book, before).npv()
    assert predicted.after() == on(book, after).npv()
    assert predicted.actual() == predicted.after() - predicted.before()
    rows = predicted.records()
    assert abs(sum(rows["value"]) - predicted.first_order()) < 1e-9 * abs(predicted.first_order())
    by_axis = predicted.by_axis()
    axes = dict(zip(by_axis["axis"], by_axis["value"]))
    # Every axis is reported; only the two that moved carry anything.
    assert {axis for axis, v in axes.items() if v != 0.0} == {"rate", "fx"}
    assert abs(sum(axes.values()) - predicted.first_order()) < 1e-9 * abs(predicted.first_order())
    assert abs(
        predicted.first_order() + predicted.quadratic() + predicted.residual() - predicted.actual()
    ) < 1e-9 * abs(predicted.actual())
    # The moved inputs are the curve's parameters and the spot, by name.
    names = rows["input"]
    assert any("EURUSD" in name or "fx" in name.lower() for name in names), names


def test_the_step_explain_telescopes_and_reconciles(book):
    before, after = market(0.0, 1.08), market(0.002, 1.10)
    explained = hlx.risk.explain_pnl(book, before, after)
    assert explained.order() == hlx.risk.default_order()
    assert set(hlx.risk.default_order()) >= {"rate", "fx"}
    legs = explained.records()
    assert abs(sum(legs["value"]) - explained.actual()) < 1e-9 * abs(explained.actual())
    # The unexplained leg has no axis, and is carried as an empty cell rather
    # than dropped: the legs would stop summing to the move if it vanished.
    unexplained = sum(v for axis, v in legs.to_rows() if not axis)
    assert abs(explained.explained() + unexplained - explained.actual()) < 1e-9 * abs(explained.actual())
    reordered = hlx.risk.explain_pnl(book, before, after, order=["fx", "rate"])
    assert reordered.order() == ["fx", "rate"]
    assert abs(reordered.actual() - explained.actual()) < 1e-9
    predicted = hlx.risk.predicted_pnl(book, before, after)
    reconciled = hlx.risk.reconcile(predicted, explained)
    rows = reconciled.records()
    assert abs(sum(rows["difference"]) - reconciled.total_difference()) < 1e-9
    assert all(abs(e - p - d) < 1e-9 for _, p, e, d, *_ in rows.to_rows())
    # The columns carry their terms: the ladder's leg is what was explained,
    # the first order from risk what was predicted.
    rate = next(row for row in rows.to_rows() if row[0] == "rate")
    first = dict(predicted.by_axis().to_rows())["rate"]
    ladder = dict(explained.records().to_rows())["rate"]
    assert rate[1:4] == (first, ladder, ladder - first)


def test_the_refusals(book):
    before = market(0.0, 1.08)
    with pytest.raises(ValueError, match="security_spread"):
        hlx.risk.explain_pnl(book, before, market(0.002, 1.10), order=["vega"])
    wider = market(0.0, 1.08).with_discount("GBP", hlx.curves.DiscountCurve(R, PILLARS))
    with pytest.raises(ValueError):
        hlx.risk.predicted_pnl(book, before, wider)
    with pytest.raises(ValueError):
        hlx.risk.explain_pnl(book, before, wider)


def test_a_market_under_a_scenario_is_explained_on_its_axis(book):
    """A scenario shock wraps a curve and moves no parameter: the ladder takes
    the wrapped curve at the rate step, so the actual is the revaluation and
    the rate leg carries it. The prediction from risk cannot see the move and
    refuses by name, rather than reporting it all as residual."""
    before = market(0.0, 1.08)
    after = before.under(hlx.Scenario("up 10bp").shift("rate", 0.001))
    explained = hlx.risk.explain_pnl(book, before, after)
    assert explained.after() == on(book, after).npv()
    assert explained.actual() == on(book, after).npv() - on(book, before).npv()
    legs = dict(explained.records().to_rows())
    assert abs(legs["rate"] - explained.actual()) < 1e-6
    assert all(v == 0.0 for axis, v in legs.items() if axis != "rate")
    with pytest.raises(ValueError, match="scenario shock"):
        hlx.risk.predicted_pnl(book, before, after)


def test_the_quadratic_splits_by_axis_pair_and_the_rows_decompose(book):
    before, after = market(0.0, 1.08), market(0.002, 1.10)
    predicted = hlx.risk.predicted_pnl(book, before, after)
    own = dict(predicted.own_gamma().to_rows())
    cross = {(a, b): v for a, b, v in predicted.cross_gamma().to_rows()}
    assert set(own) == {"rate", "fx"}
    assert set(cross) == {("rate", "fx")}
    # The value is the spot times a curve value: linear in the spot, so the FX
    # group has no own gamma, and the pieces close to the one-pass quadratic.
    assert own["fx"] == 0.0
    pieces = sum(own.values()) + sum(cross.values())
    scale = sum(abs(v) for v in own.values()) + sum(abs(v) for v in cross.values())
    assert abs(pieces + predicted.gamma_closure() - predicted.quadratic()) <= 1e-12 * scale
    assert abs(predicted.gamma_closure()) <= 1e-12 * scale

    reconciled = hlx.risk.reconcile(predicted, hlx.risk.explain_pnl(book, before, after, order=["rate", "fx"]))
    rows = reconciled.records()
    assert rows.columns == ["axis", "predicted", "explained", "difference", "own_gamma", "cross_gamma", "residual"]
    for axis, _, _, difference, own_gamma, cross_gamma, residual in rows.to_rows():
        assert abs(own_gamma + cross_gamma + residual - difference) <= 1e-9 * (1.0 + abs(difference)), axis
    by_axis = {row[0]: row for row in rows.to_rows()}
    # Rate moved first, so its row has no cross gamma; the FX row carries the
    # pair's cross term and, being linear, no own gamma.
    assert by_axis["rate"][5] == 0.0
    assert by_axis["fx"][4] == 0.0
    assert by_axis["fx"][5] == cross[("rate", "fx")]
    assert abs(sum(rows["residual"]) - reconciled.total_residual()) < 1e-9
    assert abs(reconciled.total_residual() - predicted.gamma_closure() - predicted.residual()) <= 1e-9 * (1.0 + abs(predicted.actual()))


def test_each_pnl_reading_says_which_of_the_two_it_is():
    """`risk.explain_pnl` reads between two markets and `Book.explain_pnl` between
    two dates of one; each names the other, so neither reads as a duplicate."""
    for free, method in (
        (hlx.risk.explain_pnl, hlx.Book.explain_pnl),
        (hlx.risk.predicted_pnl, hlx.Book.predicted_pnl),
        (hlx.risk.reset_pnl, hlx.Book.reset_pnl),
    ):
        assert "two **markets**" in free.__doc__ and f"Book.{method.__name__}" in free.__doc__
        assert "risk." in method.__doc__
    assert "two readings, not one under two paths" in hlx.risk.__doc__
