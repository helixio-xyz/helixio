"""A bond's quote is a market input: held by identifier, with the security
spread derived from it.

Also covers the quote's passage through a keyed fetch and a pickle. The
reference data and prices are made up.
"""

import datetime as dt
import math
import pickle

import pytest

import helixio as hlx

AS_OF = dt.date(2026, 10, 2)
UST, TICKER = "US0000000004", "UST 4.5 2033"


def ust(**terms):
    return hlx.bonds.BondSpec(
        UST, "USD", "2023-11-15", "2033-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA", aliases=[TICKER], **terms,
    )


def flat(rate=0.04, on=AS_OF):
    pillars = [
        (dt.date(on.year + years, 1, 1), math.exp(-rate * ((dt.date(on.year + years, 1, 1) - on).days / 365.0)))
        for years in (2, 10, 30)
    ]
    return hlx.curves.DiscountCurve(on, pillars)


def curves(rate=0.04):
    return hlx.MarketContext(AS_OF).with_data_source(None).with_discount("USD", flat(rate))


def market(rate=0.04):
    return curves(rate).with_securities([ust()])


def bond():
    return ust().to_bond()


def residual(m, price=98.5, basis="clean"):
    """Zero where the bond reprices to `price` on the spread pinned under it."""
    return hlx.bonds.z_spread(bond(), m, price, basis, security_spread=UST)


# --- A market holds a bond quote by identifier --------------------------------


def test_a_quote_is_bound_and_read_back():
    quoted = market().with_bond_quote(UST, 98.5, "clean")
    assert quoted.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    assert quoted.try_bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    assert ("bond_quote", UST) in quoted.contents()
    assert quoted.has("bond_quote", UST) and quoted.has("security-spread", UST)
    assert market().try_bond_quote(UST) is None
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        market().bond_quote(UST)
    assert (caught.value.kind, caught.value.key) == ("bond_quote", UST)


def test_a_quote_for_an_unknown_security_is_refused():
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        curves().with_bond_quote(UST, 98.5, "clean")
    assert (caught.value.kind, caught.value.key) == ("security", UST)


def test_a_quote_bound_by_an_alias_lands_on_the_security():
    quoted = market().with_bond_quote(TICKER, 98.5, "clean")
    assert quoted.bond_quote(UST) == quoted.bond_quote(TICKER) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    assert [key for kind, key in quoted.contents() if kind == "bond_quote"] == [UST]
    assert quoted.has("security-spread", UST) and not quoted.has("security-spread", TICKER)


def test_a_quote_without_its_discount_curve_is_refused():
    no_curve = hlx.MarketContext(AS_OF).with_data_source(None).with_securities([ust()])
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        no_curve.with_bond_quote(UST, 98.5, "clean")
    assert (caught.value.kind, caught.value.key) == ("discount", "USD")
    # A spread is pinned as it is: it needs no curve.
    assert no_curve.with_bond_quote(UST, 0.0125, "spread").bond_quote(UST) == (0.0125, hlx.bonds.BondMeasure.Spread)


def test_a_measure_outside_the_four_is_refused_by_name():
    with pytest.raises(ValueError, match="mid"):
        market().with_bond_quote(UST, 98.5, "mid")


# --- A held quote determines the security spread ------------------------------


def test_a_bond_values_to_its_clean_quote():
    quoted = market().with_bond_quote(UST, 98.5, "clean")
    assert residual(quoted) == pytest.approx(0.0, abs=1e-7)
    settlement = bond().settlement_date(AS_OF)
    dirty = 98.5 + bond().accrued(settlement)
    on_quote = hlx.products.callable_bond(bond(), [], security_spread=UST)
    book = hlx.Book().add("BOND-1", on_quote, 1.0).attach_market(quoted)
    assert settlement == AS_OF, "the specification settles on the trade date"
    assert book.npv() == pytest.approx(dirty, abs=1e-6)
    # Said dirty, the same price pins the same spread.
    by_dirty = market().with_bond_quote(UST, dirty, "dirty")
    assert residual(by_dirty, dirty, "dirty") == pytest.approx(0.0, abs=1e-7)
    assert on_quote.npv(by_dirty) == pytest.approx(on_quote.npv(quoted), abs=1e-6)


def test_a_yield_quote_and_a_price_quote_agree():
    settlement = bond().settlement_date(AS_OF)
    clean = bond().price(0.047, settlement, "clean")
    assert bond().yield_(clean, settlement, "clean") == pytest.approx(0.047, abs=1e-10)
    by_yield = market().with_bond_quote(UST, 0.047, "yield")
    by_price = market().with_bond_quote(UST, clean, "clean")
    on_quote = hlx.products.callable_bond(bond(), [], security_spread=UST)
    assert on_quote.npv(by_yield) == pytest.approx(on_quote.npv(by_price), abs=1e-6)
    assert by_yield.bond_quote(UST) == (0.047, hlx.bonds.BondMeasure.Yield), "the market holds what was observed"


def test_a_spread_quote_is_pinned_directly():
    quoted = market().with_bond_quote(UST, 0.0125, "spread")
    by_hand = market().with_security_spread(UST, hlx.curves.SpreadCurve.flat(AS_OF, 0.0125))
    on_quote = hlx.products.callable_bond(bond(), [], security_spread=UST)
    assert on_quote.npv(quoted) == on_quote.npv(by_hand)


def test_rebuilding_the_discount_curve_solves_the_spread_again():
    quoted = market().with_bond_quote(UST, 98.5, "clean")
    moved = quoted.with_discount("USD", flat(0.05))
    assert residual(moved) == pytest.approx(0.0, abs=1e-7)
    assert moved.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    on_quote = hlx.products.callable_bond(bond(), [], security_spread=UST)
    assert on_quote.npv(moved) == pytest.approx(on_quote.npv(quoted), abs=1e-6)


# --- The quote in a demand, a fetch and a pickle ------------------------------


def test_a_book_demands_the_quote_of_the_bond_it_reads():
    on_quote = hlx.products.callable_bond(bond(), [], security_spread=UST)
    book = hlx.Book().add("BOND-1", on_quote, 1.0)
    assert market().demand(book).bond_quotes == [UST]
    assert market().with_bond_quote(UST, 98.5, "clean").demand(book).bond_quotes == []
    unresolved = curves().demand(book).unresolved.to_dict()
    assert unresolved["curve"] == [f"security-spread({UST})"]
    assert UST in unresolved["reason"][0]


class Desk:
    """Reference data and closing prices from one object: `securities(ask)`
    and `fetch(demand, as_of)`, counting the calls to each."""

    def __init__(self, prices=None, holds=(UST,)):
        self.prices = {UST: 98.5} if prices is None else dict(prices)
        self.holds = set(holds)
        self.asks, self.demands = [], []

    def securities(self, ask):
        self.asks.append(ask)
        return {i: ust() for i in ask.ids if i in self.holds}

    def fetch(self, demand, as_of):
        self.demands.append(demand)
        return hlx.MarketData(
            bond_quotes=[(i, as_of, self.prices[i], "clean") for i in demand.bond_quotes if i in self.prices]
        )


def test_a_keyed_fetch_of_a_quote_fetches_its_security_first():
    desk = Desk()
    receiver = hlx.MarketContext(AS_OF).with_discount("USD", flat()).with_data_source(desk)
    built = receiver.fetch([("bond_quote", UST)])
    assert built.has("security", UST) and built.has("security-spread", UST)
    assert built.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    assert (len(desk.asks), len(desk.demands)) == (1, 1)
    assert desk.asks[0].ids == [UST] and desk.asks[0].quotes_as_of is None
    assert desk.demands[0].bond_quotes == [UST]
    assert built.last_fetch().to_dict() == {
        "family": ["bond_quote"], "key": [UST], "status": ["answered"], "reason": [""],
    }
    assert not receiver.has("security", UST), "the receiver is unchanged"


def test_an_unanswered_security_is_refused_naming_it_before_any_fetch():
    desk = Desk(holds=())
    market_ = hlx.MarketContext(AS_OF).with_discount("USD", flat()).with_data_source(desk)
    with pytest.raises(hlx.SnapshotError, match=UST) as caught:
        market_.fetch([("bond_quote", UST)])
    assert caught.value.gaps.to_dict() == {"family": ["security"], "key": [UST]}
    assert desk.demands == [], "the market-data port is not called"


def test_a_missing_quote_is_a_gap_under_its_own_family():
    desk = Desk(prices={})
    with pytest.raises(hlx.SnapshotError) as caught:
        market().with_data_source(desk).fetch([("bond_quote", UST)])
    assert caught.value.gaps.to_dict() == {"family": ["bond_quote"], "key": [UST]}


def test_a_quoted_market_survives_a_pickle():
    quoted = market().with_bond_quote(UST, 98.5, "clean")
    back = pickle.loads(pickle.dumps(quoted))
    assert back == quoted
    assert back.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)
    assert residual(back) == pytest.approx(0.0, abs=1e-7)
