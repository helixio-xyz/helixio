"""Asking a source again for what a market fetched, from Python.

A source's optional `refresh(demand, as_of)` is used where it has one and its
`fetch` otherwise; a plain fetch never reaches `refresh`; the market, a book
and a portfolio each refresh, and a refusal leaves them as they were.
The quotes here are made up.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
AS_OF = D(2026, 10, 2)
TENORS = ["1Y", "2Y", "5Y", "10Y"]
RECIPES = [hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "telescoping"})]
KEYS = [("discount", "USD"), ("fx", "EUR/USD")]


class Desk:
    """A desk whose levels the test moves, counting `fetch` calls."""

    def __init__(self):
        self.rate = 0.040
        self.spot = 1.10
        self.fetches = 0
        self.down = False

    def recipes(self, ask):
        return RECIPES

    def answer(self, demand, as_of):
        if self.down:
            raise RuntimeError("the desk is down")
        wanted = set(demand.strips["template"])
        return hlx.MarketData(
            strips=[
                ("USD-SOFR-OIS", as_of, [(t, self.rate + 0.0005 * i) for i, t in enumerate(TENORS)])
            ]
            if "USD-SOFR-OIS" in wanted
            else [],
            fx=[("EUR/USD", as_of, self.spot)] if len(demand.fx) else [],
        )

    def fetch(self, demand, as_of):
        self.fetches += 1
        return self.answer(demand, as_of)


class RefreshingDesk(Desk):
    """A desk with a `refresh` port of its own, counting it and keeping the
    demands it carried."""

    def __init__(self):
        super().__init__()
        self.refreshes = 0
        self.refreshed = []

    def refresh(self, demand, as_of):
        self.refreshes += 1
        self.refreshed.append(demand)
        return self.answer(demand, as_of)


def fetched(desk):
    return hlx.MarketContext(AS_OF).with_data_source(desk).fetch(KEYS)


def spot(market):
    return market.fx_rate("EUR", "USD")


def df(market):
    return market.discount_factor("USD", D(2031, 10, 2))


def swap_book(desk):
    swap = hlx.templates.get("USD-SOFR-OIS").swap(AS_OF).with_fixed_rate(0.03).build()
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    return hlx.Book().add("T0", swap, 1.0).attach_market(market)


def test_a_source_with_a_refresh_method_is_asked_through_it():
    desk = RefreshingDesk()
    market = fetched(desk)
    desk.rate, desk.spot = 0.045, 1.20

    refreshed = market.refresh()

    assert (desk.fetches, desk.refreshes) == (1, 1)
    assert spot(refreshed) == 1.20
    assert df(refreshed) < df(market)
    assert spot(market) == 1.10, "the receiver is unchanged"
    asked = desk.refreshed[0]
    assert list(asked.strips["template"]) == ["USD-SOFR-OIS"]
    assert len(asked.fx) == 1


def test_a_source_without_one_is_asked_through_fetch():
    desk = Desk()
    market = fetched(desk)
    desk.spot = 1.20

    refreshed = market.refresh()

    assert desk.fetches == 2
    assert spot(refreshed) == 1.20


def test_a_plain_fetch_never_calls_refresh():
    desk = RefreshingDesk()
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    market = market.fetch([("discount", "USD")]).fetch([("fx", "EUR/USD")])
    assert (desk.fetches, desk.refreshes) == (2, 0)

    market.refresh()
    assert (desk.fetches, desk.refreshes) == (2, 1), "two fetches, one refresh"


def test_a_market_that_fetched_nothing_calls_no_source():
    desk = RefreshingDesk()
    pinned = hlx.MarketContext(AS_OF).with_data_source(desk).with_fx_rates({"EUR/USD": 1.15})
    assert pinned.refresh() == pinned
    assert (desk.fetches, desk.refreshes) == (0, 0)


def test_a_pinned_spot_survives_a_refresh():
    desk = RefreshingDesk()
    market = fetched(desk).with_fx_rates({"EUR/USD": 1.15})
    desk.spot = 1.20

    refreshed = market.refresh()

    assert spot(refreshed) == 1.15
    assert len(desk.refreshed[0].fx) == 0, "the pinned spot is not asked"


def test_a_refresh_writes_a_fetch_report():
    desk = RefreshingDesk()
    report = fetched(desk).refresh().last_fetch()
    assert set(report["status"]) == {"answered"}
    assert {"strip", "fx"} <= set(report["family"])


def test_a_failing_source_raises_and_changes_nothing():
    desk = RefreshingDesk()
    market = fetched(desk)
    desk.down = True
    with pytest.raises(hlx.SourceError) as raised:
        market.refresh()
    assert isinstance(raised.value.__cause__, RuntimeError)
    assert spot(market) == 1.10


def test_an_offline_market_names_what_it_fetched_as_gaps():
    market = fetched(RefreshingDesk()).with_data_source(None)
    with pytest.raises(hlx.SnapshotError) as raised:
        market.refresh()
    assert len(raised.value.gaps) >= 2


def test_a_refresh_that_returns_the_wrong_type_is_refused():
    class Wrong(Desk):
        def refresh(self, demand, as_of):
            return {}

    with pytest.raises(hlx.SourceError, match="refresh must return a helixio.MarketData"):
        fetched(Wrong()).refresh()


def test_a_book_refreshes_in_place():
    desk = RefreshingDesk()
    book = swap_book(desk)
    book.fetch_market_data(as_of=AS_OF)
    before = book.npv(as_of=AS_OF)
    desk.rate = 0.045

    book.refresh_market_data(as_of=AS_OF)

    assert (desk.fetches, desk.refreshes) == (1, 1)
    assert book.npv(as_of=AS_OF) != before
    assert "answered" in set(book.last_fetch()["status"])


def test_a_refused_book_refresh_keeps_the_market_it_had():
    desk = RefreshingDesk()
    book = swap_book(desk)
    book.fetch_market_data(as_of=AS_OF)
    before = book.npv(as_of=AS_OF)
    desk.down = True
    with pytest.raises(hlx.SourceError):
        book.refresh_market_data(as_of=AS_OF)
    desk.down = False
    assert book.npv(as_of=AS_OF) == before
    assert desk.refreshes == 1 and desk.fetches == 1


def test_a_portfolio_refreshes_in_place():
    desk = RefreshingDesk()
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    portfolio = hlx.Portfolio([swap_book(desk)]).attach_market(market)
    portfolio.fetch_market_data(as_of=AS_OF)
    before = df(portfolio.market_context())
    desk.rate = 0.045

    portfolio.refresh_market_data(as_of=AS_OF)

    assert desk.refreshes == 1
    assert df(portfolio.market_context()) < before
