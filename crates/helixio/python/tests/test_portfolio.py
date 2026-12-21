"""A portfolio: books held on one shared market and reporting currency, sliced
and grouped by their metadata, and consolidated into one book."""

import copy
import pickle

import pytest

import helixio as hlx

from portfolio_desk import D1, D2, FIELDS, Desk, books, desk_market, gilts, portfolio, sums, swap, swaps, treasuries

DV01_BY_CURVE = hlx.risk.rates.DV01_BY_CURVE


def names(held):
    return [book.label("name") for book in held.books()]


def ids(book):
    return [trade.id for trade in book.trades()]


# --- Holding ------------------------------------------------------------------


def test_books_are_listed_in_order():
    held = hlx.Portfolio([hlx.Book(name="A"), hlx.Book(name="B"), hlx.Book(name="C")])
    assert len(held) == 3 and names(held) == ["A", "B", "C"]
    assert "3 books" in repr(held)


def test_an_empty_portfolio():
    for empty in (hlx.Portfolio(), hlx.Portfolio([])):
        assert len(empty) == 0 and empty.books() == []
        assert len(empty.consolidated()) == 0
        assert empty.by("desk") == []


def test_a_member_books_own_market_is_not_read():
    held, desk = portfolio()
    on_d1 = held.market_context()
    elsewhere = hlx.Book(swaps(), market=desk_market(desk).on(D1))  # fetched later, at moved levels
    alone = hlx.Book(swaps(), market=on_d1).npv(as_of=D1)
    assert elsewhere.npv(as_of=D1) != alone
    joined = hlx.Portfolio([elsewhere], market=on_d1)
    assert joined.consolidated().npv(as_of=D1) == alone
    assert joined.books()[0].market_context() is None
    assert elsewhere.market_context() is not None, "the book given is left as it was"


def test_a_portfolio_with_no_market_groups_but_does_not_value():
    held = hlx.Portfolio(books(), reporting_currency="USD")
    assert held.market_context() is None
    assert [key for key, _ in held.by("desk")] == [("RATES",), ("GOVT",)]
    assert names(held.matching(desk="GOVT")) == ["UST", "GILTS"]
    offline = hlx.Portfolio(books(), reporting_currency="USD", market=hlx.MarketContext(D2).with_data_source(None))
    with pytest.raises(hlx.PricingError, match="no snapshot as of 2026-10-01"):
        offline.consolidated().npv(as_of=D1)
    with pytest.raises(hlx.PricingError, match="no snapshot as of 2026-10-01"):
        offline.report(["npv"], as_of=D1, by="desk")


# --- Slicing ------------------------------------------------------------------


def test_a_portfolio_is_sliced_by_one_field():
    rates = hlx.Portfolio([hlx.Book(name="1", desk="RATES"), hlx.Book(name="2", desk="GOVT"), hlx.Book(name="3", desk="RATES")])
    assert names(rates.matching(desk="RATES")) == ["1", "3"]


def test_a_slice_states_two_fields_and_keeps_the_market_and_currency():
    held, desk = portfolio()
    both = held.matching(desk="GOVT", trading_location="LDN")
    assert names(both) == ["GILTS"]
    assert both.market_context().dates() == [D1]
    assert both.consolidated().npv(as_of=D1) == held.by("name")[2][1].npv(as_of=D1)
    assert desk.calls == 1


def test_empty_text_selects_the_books_where_a_field_is_unset():
    held, _ = portfolio()
    assert names(held.matching(accounting_treatment="")) == ["GILTS"]
    assert names(held.matching(accounting_treatment=None)) == ["GILTS"]
    assert len(held.matching(business="")) == 3
    assert len(held.matching()) == 3


def test_a_selection_no_book_meets_is_an_empty_portfolio():
    held, _ = portfolio()
    assert len(held.matching(desk="FX")) == 0
    assert len(held.matching(desk="govt")) == 0, "values are compared exactly"


# --- Grouping -----------------------------------------------------------------


def test_grouping_by_one_field():
    held = hlx.Portfolio(
        [hlx.Book(swaps(), desk="RATES"), hlx.Book(treasuries(), desk="GOVT"), hlx.Book(gilts(), desk="RATES")]
    )
    groups = held.by("desk")
    assert [key for key, _ in groups] == [("RATES",), ("GOVT",)]
    assert ids(groups[0][1]) == ["OLD", "NEW", "GILT"] and ids(groups[1][1]) == ["UST"]


def test_grouping_by_two_fields():
    held, _ = portfolio()
    groups = held.by("desk", "trading_location")
    assert [key for key, _ in groups] == [("RATES", "LDN"), ("GOVT", "NYC"), ("GOVT", "LDN")]
    by_location = held.by("trading_location")
    assert [key for key, _ in by_location] == [("LDN",), ("NYC",)]
    assert ids(by_location[0][1]) == ["OLD", "NEW", "GILT"]
    values = [book.npv(as_of=D1) for _, book in by_location]
    assert sums(values, held.consolidated().npv(as_of=D1))
    assert sum(len(book) for _, book in by_location) == 4


def test_a_book_with_the_field_unset_groups_under_empty_text():
    held, _ = portfolio()
    groups = held.by("accounting_treatment")
    assert [key for key, _ in groups] == [("FVTPL",), ("",)]
    assert ids(groups[1][1]) == ["GILT"]
    assert [key for key, _ in held.by("business")] == [("",)]


def test_grouping_by_name():
    held, _ = portfolio()
    groups = held.by("name")
    assert [key for key, _ in groups] == [("SWAPS",), ("UST",), ("GILTS",)]
    [(key, whole)] = held.by()
    assert key == () and whole == held.consolidated()


def test_a_field_name_outside_the_six_is_refused_before_any_valuation():
    held = hlx.Portfolio(books())  # no market: a valuation would fail first
    calls = (
        lambda: held.by("dsek"),
        lambda: held.matching(dsek="RATES"),
        lambda: held.report(["npv"], as_of=D1, by="dsek"),
        lambda: held.report(["npv"], as_of=D1, by=["desk", "dsek"]),
        lambda: held.explain_pnl(D1, D2, by="dsek"),
    )
    for call in calls:
        with pytest.raises(ValueError) as refused:
            call()
        assert all(field in str(refused.value) for field in FIELDS)


# --- Consolidating ------------------------------------------------------------


def test_the_consolidated_value_is_that_of_one_book_of_the_same_trades():
    held, _ = portfolio()
    whole = held.consolidated()
    direct = hlx.Book(swaps() + treasuries() + gilts(), reporting_currency="USD", market=held.market_context())
    assert ids(whole) == ["OLD", "NEW", "UST", "GILT"]
    assert whole.npv(as_of=D1) == direct.npv(as_of=D1)
    measures = ["npv", hlx.risk.rates.DV01, DV01_BY_CURVE, hlx.risk.fx.FX_DELTA]
    assert whole.report(measures, as_of=D1).to_dict() == direct.report(measures, as_of=D1).to_dict()
    assert whole.npv_by_trade(as_of=D1).to_dict() == direct.npv_by_trade(as_of=D1).to_dict()


def test_consolidated_risk_nets_across_books():
    held, _ = portfolio()
    one = swap(D1, 0.04)
    netted = hlx.Portfolio(
        [hlx.Book([("T1", one, 1.0)]), hlx.Book([("T1", one, -1.0)])], market=held.market_context()
    ).consolidated()
    assert ids(netted) == ["T1", "T1"], "repeated ids keep both rows"
    assert len(netted.npv_by_trade(as_of=D1)) == 2
    assert netted.npv(as_of=D1) == 0.0
    one_side = hlx.Book([("T1", one, 1.0)], market=held.market_context()).report([hlx.risk.rates.DV01], as_of=D1)
    by_curve = netted.report([DV01_BY_CURVE], as_of=D1)["value"]
    assert by_curve and all(abs(v) <= 1e-9 * abs(one_side["value"][0]) for v in by_curve)


def test_a_handed_back_book_carries_the_metadata_its_members_share():
    held, _ = portfolio()
    govt = held.by("desk")[1][1]
    assert govt.label("desk") == "GOVT"
    assert [govt.label(f) for f in ("name", "trading_location", "accounting_treatment")] == [None, None, None]
    single = held.by("name")[0][1]
    assert [single.label(f) for f in FIELDS] == [held.books()[0].label(f) for f in FIELDS]
    assert [held.consolidated().label(f) for f in FIELDS] == [None] * 6
    assert hlx.Portfolio(books()[:2]).consolidated().label("accounting_treatment") == "FVTPL"


def test_a_mixed_currency_portfolio_states_its_reporting_currency():
    held, _ = portfolio()
    offline = held.market_context().with_data_source(None)
    unstated = hlx.Portfolio(books(), market=offline)
    direct = hlx.Book(swaps() + gilts(), market=offline)
    # On a market with a source, attaching fetches, and the fetch needs the currency: as for a book.
    for build in (hlx.Portfolio, lambda books, market: hlx.Book(swaps() + gilts(), market=market)):
        with pytest.raises(hlx.PricingError, match="declare a reporting currency"):
            build(books(), market=held.market_context())
    with pytest.raises(hlx.PricingError, match="declare a reporting currency") as refused:
        unstated.consolidated().npv(as_of=D1)
    with pytest.raises(hlx.PricingError) as of_a_book:
        direct.npv(as_of=D1)
    assert str(refused.value) == str(of_a_book.value)
    with pytest.raises(hlx.HelixError, match="declare a reporting currency"):
        unstated.report([hlx.risk.rates.DV01], as_of=D1, by="trading_location")
    assert unstated.matching(desk="RATES").consolidated().npv(as_of=D1) != 0.0, "one currency needs none"
    in_usd = unstated.reporting_in("USD")
    assert in_usd.consolidated().npv(as_of=D1) == held.consolidated().npv(as_of=D1)
    gilt = in_usd.by("name")[2][1]
    own = hlx.Book(gilts(), market=held.market_context()).npv(as_of=D1)
    assert gilt.npv(as_of=D1) == pytest.approx(own * 1.30, rel=1e-3), "converted at GBP/USD"


# --- Copying and pickling -----------------------------------------------------


def test_a_portfolio_copies_and_pickles():
    held, desk = portfolio()
    value = held.consolidated().npv(as_of=D1)
    for other in (copy.copy(held), copy.deepcopy(held), pickle.loads(pickle.dumps(held))):
        assert other == held and other is not held
        assert names(other) == ["SWAPS", "UST", "GILTS"]
        assert [b.label("desk") for b in other.books()] == ["RATES", "GOVT", "GOVT"]
        assert other.market_context().dates() == [D1]
        assert other.consolidated().npv(as_of=D1) == value
        assert other.report(["npv"], as_of=D1, by="desk").to_dict() == held.report(["npv"], as_of=D1, by="desk").to_dict()
    assert held != hlx.Portfolio(books()[:2], reporting_currency="USD")
    assert held != held.reporting_in("GBP")
    assert desk.calls == 1


def test_attaching_a_market_fetches_once_for_all_the_books():
    desk = Desk()
    held = hlx.Portfolio(books(), reporting_currency="USD")
    assert held.attach_market(desk_market(desk).on(D1)) is held
    assert desk.calls == 1
    held.fetch_market_data(as_of=D1)
    held.report(["npv"], by="name")
    assert desk.calls == 1, "a date already held asks nothing"
    held.fetch_market_data(as_of=D2)
    assert desk.calls == 2 and held.market_context().dates() == [D1, D2]
