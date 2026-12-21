"""The two readings a portfolio gives by group from one call: the risk report
and the P&L explain_pnl, read on one pair of markets and summing to the portfolio."""

import pytest

import helixio as hlx

from portfolio_desk import D1, D2, LATER, books, portfolio, sums

NPV, DV01, DV01_BY_CURVE = hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.DV01_BY_CURVE
MEASURES = [NPV, DV01, DV01_BY_CURVE]
BOOK_COLUMNS = ["measure", "label", "value", "scale", "curve", "date"]


def rows(table):
    data = table.to_dict()
    return list(zip(*(data[column] for column in data)))


# --- The grouped report -------------------------------------------------------


def test_dv01_by_desk_is_each_desks_own_report_under_a_desk_column():
    held, desk = portfolio()
    table = held.report([NPV, DV01], as_of=D1, by="desk")
    assert list(table.to_dict()) == ["desk", *BOOK_COLUMNS]
    assert table["desk"] == ["RATES", "RATES", "GOVT", "GOVT"]
    expected = []
    for (key,), book in held.by("desk"):
        expected += [(key, *row) for row in rows(book.report([NPV, DV01], as_of=D1))]
    assert rows(table) == expected
    assert held.report([NPV, DV01], by=["desk"]).to_dict() == table.to_dict(), "the market's date by default"
    assert desk.calls == 1


def test_two_grouping_fields_open_the_table_in_order():
    held, _ = portfolio()
    table = held.report(MEASURES, as_of=D1, by=["desk", "accounting_treatment"])
    assert list(table.to_dict())[:2] == ["desk", "accounting_treatment"]
    keys = list(dict.fromkeys(zip(table["desk"], table["accounting_treatment"])))
    assert keys == [("RATES", "FVTPL"), ("GOVT", "FVTPL"), ("GOVT", "")]


def test_a_group_with_the_field_unset_carries_empty_text():
    held, _ = portfolio()
    table = held.report([NPV], as_of=D1, by="business")
    assert table["business"] == [""]
    assert table["value"] == [held.consolidated().npv(as_of=D1)]


def test_an_ungrouped_report_is_the_consolidated_report():
    held, _ = portfolio()
    table = held.report(MEASURES, as_of=D1)
    assert table.to_dict() == held.consolidated().report(MEASURES, as_of=D1).to_dict()
    assert list(table.to_dict()) == BOOK_COLUMNS
    assert held.report(MEASURES, as_of=D1, by=[]).to_dict() == table.to_dict()
    assert held.report("npv", as_of=D1).to_dict() == held.report([NPV], as_of=D1).to_dict()


def test_first_order_measures_sum_across_groups_to_the_consolidated_figure():
    held, _ = portfolio()
    whole = held.report(MEASURES, as_of=D1)
    assert "discount(GBP)" in whole["label"]
    for by in ("desk", "trading_location", "name"):
        grouped = held.report(MEASURES, as_of=D1, by=by)
        for measure, label, value in zip(whole["measure"], whole["label"], whole["value"]):
            parts = [
                v
                for m, l, v in zip(grouped["measure"], grouped["label"], grouped["value"])
                if (m, l) == (measure, label)
            ]
            assert sums(parts, value), (by, measure, label)


def test_a_grouped_report_is_refused_as_a_books_report_is():
    held, desk = portfolio()
    bumped = hlx.risk.credit.RECOVERY_BUMPED
    with pytest.raises(ValueError) as refused:
        held.report([NPV, bumped], as_of=D1, by="desk")
    with pytest.raises(ValueError) as of_a_book:
        held.consolidated().report([NPV, bumped], as_of=D1)
    assert str(refused.value) == str(of_a_book.value)
    with pytest.raises(ValueError, match="measure"):
        held.report(["no-such-measure"], as_of=D1, by="desk")
    assert desk.calls == 1


# --- The grouped explain ------------------------------------------------------


def test_one_fetch_explains_many_groups_within_a_day():
    held, desk = portfolio()
    before = held.market_context()
    explained = held.explain_pnl(D1, D1, by="name")
    assert desk.calls == 2, "one fetch for three groups, not one per group"
    after = held.market_context()
    total, legs = explained.total(), explained.records()
    assert list(legs.to_dict()) == ["name", "axis", "value"]
    assert total.actual() != 0.0
    expected = []
    for (key,), book in held.by("name"):
        own = hlx.risk.explain_pnl(book, before, after).records()
        expected += [(key, axis, value) for axis, value in zip(own["axis"], own["value"])]
    assert rows(legs) == expected, "each group's legs are its own explain between the two markets"
    whole = hlx.risk.explain_pnl(held.consolidated(), before, after)
    assert total.records().to_dict() == whole.records().to_dict()
    assert (total.before(), total.after()) == (whole.before(), whole.after())


def test_legs_by_desk_across_days():
    held, desk = portfolio()
    explained = held.explain_pnl(D1, LATER, by="desk")
    assert desk.calls == 2, "the ending date is one fetch"
    total, legs = explained.total(), explained.records()
    axes = total.records()["axis"]
    assert axes[:2] == ["cash", "carry"] and axes[-1] == "" and "rate" in axes
    assert legs["desk"] == ["RATES"] * len(axes) + ["GOVT"] * len(axes)
    assert legs["axis"] == axes * 2
    assert total.cash() != 0.0 and legs["value"][0] == total.cash(), "the swaps pay the cash"
    assert abs(total.explained() - total.actual()) < 1e-6
    assert "PortfolioExplain" in repr(explained)


def test_an_ungrouped_explain_lists_the_portfolios_own_legs():
    held, _ = portfolio()
    explained = held.explain_pnl(D1, D2)
    assert explained.records().to_dict() == explained.total().records().to_dict()
    assert list(explained.records().to_dict()) == ["axis", "value"]


@pytest.mark.parametrize("end", [D1, D2, LATER])
@pytest.mark.parametrize("by", ["name", ["desk", "trading_location"], "accounting_treatment"])
def test_group_legs_sum_to_the_portfolios_legs(end, by):
    held, _ = portfolio()
    explained = held.explain_pnl(D1, end, by=by)
    total, legs = explained.total(), explained.records()
    for axis, value in zip(total.records()["axis"], total.records()["value"]):
        parts = [v for a, v in zip(legs["axis"], legs["value"]) if a == axis]
        assert len(parts) == len(held.by(*([by] if isinstance(by, str) else by)))
        assert sums(parts, value), axis
    # Each group's legs sum to its actual P&L, so the groups' actuals sum to the portfolio's.
    assert abs(sum(legs["value"]) - total.actual()) <= 1e-9 * sum(abs(v) for v in legs["value"]) + 1e-6
    moved = {a for a, v in zip(legs["axis"], legs["value"]) if v != 0.0}
    assert {"rate", "fx", "security_spread"} <= moved


def test_the_axis_order_is_shared_by_the_portfolio_and_its_groups():
    held, _ = portfolio()
    explained = held.explain_pnl(D1, D2, order=["fx", "rate", "security_spread"], by="desk")
    assert explained.total().order() == ["fx", "rate", "security_spread"]
    axes = explained.total().records()["axis"]
    assert axes.index("fx") < axes.index("rate") < axes.index("security_spread")
    assert explained.records()["axis"] == axes * 2


def test_a_later_report_needs_no_fetch():
    held, desk = portfolio()
    held.explain_pnl(D1, D2, by="desk")
    assert held.market_context().dates() == [D1, D2]
    calls = desk.calls
    held.report(MEASURES, as_of=D2, by="desk")
    held.consolidated().npv(as_of=D2)
    assert desk.calls == calls


@pytest.mark.parametrize("end", [D1, D2])
def test_a_failed_fetch_leaves_the_portfolios_market_as_it_was(end):
    held, desk = portfolio()
    value = held.consolidated().npv(as_of=D1)
    desk.down = True
    with pytest.raises(hlx.SourceError, match="the desk is down"):
        held.explain_pnl(D1, end, by="desk")
    market = held.market_context()
    assert market.dates() == [D1] and market.as_of() == D1
    assert held.consolidated().npv(as_of=D1) == value


def test_an_explain_from_a_date_the_portfolio_cannot_reach_is_refused():
    held = hlx.Portfolio(books(), reporting_currency="USD", market=hlx.MarketContext(D2).with_data_source(None))
    with pytest.raises(hlx.PricingError, match="no snapshot as of 2026-10-01"):
        held.explain_pnl(D1, D2, by="desk")
